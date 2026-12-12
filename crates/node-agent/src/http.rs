//! [`MachineApi`] over HTTPS, with rustls.
//! Never an invalid certificate accepted: the join trusts the public roots
//! and the CA file it is given (`QD_CA_FILE`, which `join.sh` writes after
//! checking it), and an expired machine's recovery those and `ca.crt`;
//! the renewal and Dolt's hold trust the installation's CA alone and
//! present the machine's certificate.

use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Certificate, Client, Identity, Response};
use serde_json::json;

use crate::api::{answer, classify, CallError, Issued, MachineApi, Recovery};
use crate::cert::Credentials;
use crate::registry::{NoGrant, RegistryGate, RegistryGrant};
use crate::role_backup::poll::{report_body, BackupGate};
use crate::role_backup::{Asked, Outcome};

const TIMEOUT: Duration = Duration::from_secs(30);

/// The API at its two addresses.
#[derive(Debug)]
pub struct HttpApi {
    /// The public entry point's API, `https://<domain>/api`.
    public_url: String,
    /// The internal one's, `https://<internal domain>/api` (443).
    internal_url: String,
    /// The CA file trusted for the join, PEM.
    join_ca: Option<Vec<u8>>,
    /// The data drives said at the join (`QD_DRIVES`).
    drives: Option<u16>,
}

impl HttpApi {
    pub fn new(public_url: &str, internal_url: &str, join_ca: Option<Vec<u8>>) -> Self {
        Self {
            public_url: public_url.trim_end_matches('/').to_string(),
            internal_url: internal_url.trim_end_matches('/').to_string(),
            join_ca,
            drives: None,
        }
    }

    /// Saying at the join that the machine has `drives` data drives.
    pub fn with_drives(mut self, drives: Option<u16>) -> Self {
        self.drives = drives;
        self
    }

    fn join_client(&self) -> Result<Client, CallError> {
        self.public_client(None)
    }

    /// The public entry point's client: the public roots, `QD_CA_FILE`
    /// and, for a recovery, the installation's CA (`ca.crt`).
    fn public_client(&self, ca: Option<&str>) -> Result<Client, CallError> {
        let mut client = Client::builder().timeout(TIMEOUT).https_only(true);
        if let Some(ca) = &self.join_ca {
            client = client.add_root_certificate(Certificate::from_pem(ca).map_err(local)?);
        }
        if let Some(ca) = ca {
            let ca = Certificate::from_pem(ca.as_bytes()).map_err(local)?;
            client = client.add_root_certificate(ca);
        }
        client.build().map_err(local)
    }
}

#[async_trait]
impl MachineApi for HttpApi {
    async fn join(&self, token: &str, name: &str, csr: &str) -> Result<Issued, CallError> {
        let url = format!("{}/install/join", self.public_url);
        let mut body = json!({ "token": token, "name": name, "csr": csr });
        if let Some(drives) = self.drives {
            body["drives"] = json!(drives);
        }
        let sent = self.join_client()?.post(url).json(&body).send().await;
        let (status, retry_after, body) = read(sent).await?;
        answer(status, retry_after, &body)
    }

    async fn renew(
        &self,
        identity: &Credentials,
        ca: &str,
        csr: &str,
    ) -> Result<Issued, CallError> {
        let url = format!("{}/internal/machines/renew", self.internal_url);
        let sent = machine_client(identity, ca)?
            .post(url)
            .json(&json!({ "csr": csr }))
            .send()
            .await;
        let (status, retry_after, body) = read(sent).await?;
        answer(status, retry_after, &body)
    }

    async fn recover_nonce(&self, ca: &str) -> Result<String, CallError> {
        let url = format!("{}/install/recover/nonce", self.public_url);
        let sent = self.public_client(Some(ca))?.get(url).send().await;
        let (status, retry_after, body) = read(sent).await?;
        success(status, retry_after)?;
        let nonce: serde_json::Value =
            serde_json::from_slice(&body).map_err(|_| CallError::Unavailable(status))?;
        let nonce = nonce["nonce"].as_str().filter(|n| !n.is_empty());
        nonce
            .map(str::to_string)
            .ok_or(CallError::Unavailable(status))
    }

    async fn recover(&self, ca: &str, recovery: &Recovery) -> Result<Issued, CallError> {
        let url = format!("{}/install/recover", self.public_url);
        let body = json!({
            "certificate": recovery.certificate,
            "csr": recovery.csr,
            "nonce": recovery.nonce,
            "proof": recovery.proof,
        });
        let sent = self
            .public_client(Some(ca))?
            .post(url)
            .json(&body)
            .send()
            .await;
        let (status, retry_after, body) = read(sent).await?;
        answer(status, retry_after, &body)
    }
}

/// The registry token for the machine's role (quality-sdk decision 0013).
#[async_trait]
impl RegistryGate for HttpApi {
    async fn registry(&self, identity: &Credentials, ca: &str) -> Result<RegistryGrant, NoGrant> {
        let url = format!("{}/internal/machines/registry", self.internal_url);
        let sent = machine_client(identity, ca)?.get(url).send().await;
        let (status, retry_after, body) = read(sent).await?;
        crate::registry::grant_from(status, retry_after, &body)
    }
}

/// The role's revision and what the machine runs ([`crate::rollout`]).
#[async_trait]
impl crate::rollout::RoleStateGate for HttpApi {
    async fn revision(
        &self,
        identity: &Credentials,
        ca: &str,
    ) -> Result<Option<String>, CallError> {
        let url = format!("{}/internal/machines/role-state", self.internal_url);
        let sent = machine_client(identity, ca)?.get(url).send().await;
        let (status, retry_after, body) = read(sent).await?;
        success(status, retry_after)?;
        let v: serde_json::Value =
            serde_json::from_slice(&body).map_err(|_| CallError::Unavailable(status))?;
        Ok(v["revision"].as_str().map(str::to_string))
    }

    async fn wanted(
        &self,
        identity: &Credentials,
        ca: &str,
    ) -> Result<crate::rollout::Wanted, CallError> {
        let url = format!("{}/internal/machines/role-state", self.internal_url);
        let sent = machine_client(identity, ca)?.get(url).send().await;
        let (status, retry_after, body) = read(sent).await?;
        success(status, retry_after)?;
        crate::rollout::wanted_from(&body).ok_or(CallError::Unavailable(status))
    }

    async fn report(
        &self,
        identity: &Credentials,
        ca: &str,
        body: &serde_json::Value,
    ) -> Result<(), CallError> {
        let url = format!("{}/internal/machines/role-state", self.internal_url);
        let sent = machine_client(identity, ca)?
            .put(url)
            .json(body)
            .send()
            .await;
        let (status, retry_after, _) = read(sent).await?;
        success(status, retry_after)
    }

    async fn lake_tool(&self, identity: &Credentials, ca: &str) -> Result<Vec<u8>, CallError> {
        let url = format!("{}/internal/machines/lake-drbd", self.internal_url);
        let sent = machine_client(identity, ca)?.get(url).send().await;
        let (status, retry_after, body) = read(sent).await?;
        success(status, retry_after)?;
        Ok(body)
    }
}

impl HttpApi {
    /// `GET /internal/machines/revoked`: the revoked serials, the machines'
    /// revoked moments ([`crate::revoked`]) and the renewal asked
    /// ([`crate::renew_request`]).
    pub async fn revocations(
        &self,
        identity: &Credentials,
        ca: &str,
    ) -> Result<(Vec<String>, Vec<crate::revoked::Before>, Option<String>), CallError> {
        let url = format!("{}/internal/machines/revoked", self.internal_url);
        let sent = machine_client(identity, ca)?.get(url).send().await;
        let (status, retry_after, body) = read(sent).await?;
        success(status, retry_after)?;
        let (serials, before) =
            crate::revoked::from_answer(&body).ok_or(CallError::Unavailable(status))?;
        Ok((serials, before, crate::revoked::renew_from_answer(&body)))
    }
}

/// The qd-node the core offers (gap 6 of the update tests).
#[async_trait]
impl crate::self_update::NodeGate for HttpApi {
    async fn node_binary(&self, identity: &Credentials, ca: &str) -> Result<Vec<u8>, CallError> {
        let url = format!("{}/internal/machines/qd-node", self.internal_url);
        let client = machine_client(identity, ca)?;
        // A binary of some megabytes: longer than a call's timeout.
        let sent = client
            .get(url)
            .timeout(Duration::from_secs(300))
            .send()
            .await;
        let (status, retry_after, body) = read(sent).await?;
        success(status, retry_after)?;
        Ok(body)
    }
}

/// The role backups asked of the machine, and its reports (quality-sdk
/// decision 0020).
#[async_trait]
impl BackupGate for HttpApi {
    async fn pending(&self, identity: &Credentials, ca: &str) -> Result<Vec<Asked>, CallError> {
        #[derive(serde::Deserialize)]
        struct Pending {
            role_backups: Vec<Asked>,
        }
        let url = format!("{}/internal/machines/role-backups", self.internal_url);
        let sent = machine_client(identity, ca)?.get(url).send().await;
        let (status, retry_after, body) = read(sent).await?;
        success(status, retry_after)?;
        serde_json::from_slice::<Pending>(&body)
            .map(|p| p.role_backups)
            .map_err(|_| CallError::Unavailable(status))
    }

    async fn report(
        &self,
        identity: &Credentials,
        ca: &str,
        module: &str,
        id: &str,
        outcome: &Outcome,
    ) -> Result<bool, CallError> {
        let url = format!(
            "{}/internal/machines/role-backups/{module}/{id}",
            self.internal_url
        );
        let sent = machine_client(identity, ca)?
            .put(url)
            .json(&report_body(outcome))
            .send()
            .await;
        let (status, retry_after, _) = read(sent).await?;
        if status == 404 {
            return Ok(false);
        }
        success(status, retry_after).map(|()| true)
    }
}

/// A client presenting the machine's certificate and trusting the
/// installation's CA alone, as renewing does.
fn machine_client(identity: &Credentials, ca: &str) -> Result<Client, CallError> {
    let identity = Identity::from_pem(identity.bundle().as_bytes()).map_err(local)?;
    Client::builder()
        .timeout(TIMEOUT)
        .https_only(true)
        .tls_built_in_root_certs(false)
        .add_root_certificate(Certificate::from_pem(ca.as_bytes()).map_err(local)?)
        .identity(identity)
        .build()
        .map_err(local)
}

/// A success status, or what the other means.
fn success(status: u16, retry_after: Option<u64>) -> Result<(), CallError> {
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(classify(status, retry_after))
    }
}

async fn read(sent: reqwest::Result<Response>) -> Result<(u16, Option<u64>, Vec<u8>), CallError> {
    let response = sent.map_err(network)?;
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok());
    let body = response.bytes().await.map_err(network)?;
    Ok((status, retry_after, body.to_vec()))
}

/// The error and its causes, as a TLS refusal hides in them.
fn network(e: reqwest::Error) -> CallError {
    let mut text = e.to_string();
    let mut cause = std::error::Error::source(&e);
    while let Some(c) = cause {
        text = format!("{text}: {c}");
        cause = c.source();
    }
    CallError::Network(text)
}

/// A client that cannot be built: the files it was given are bad.
fn local(e: reqwest::Error) -> CallError {
    CallError::Local(e.to_string())
}
