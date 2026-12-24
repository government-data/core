//! The core's client of a lake's adapter over `lake-admin/1` (decision
//! 0078, step 6): `application::lake::LakeAdmin` at the wire, HTTPS with
//! the core server's machine certificate, trusting the installation's CA
//! alone and accepting only an adapter's certificate (the role of its
//! lake's machines: `lake`, or `lake-replica` for the replica). A call
//! is tried again only when the adapter says it may be (`retryable`) or
//! did not answer. No body is logged: neither a key, a policy nor an
//! answer of `/credentials`.
//!
//! The adapter signs with its own admin user (quality-sdk decision 0019,
//! Open 1), so no admin keys are sent; a replication sends the replica's
//! root keys, read from the core's sealed store for that call, in their
//! header (`contracts::lake_admin::headers::REPLICA_ROOT_KEYS`, decision
//! 0078, amendment of 2026-12-01), never logged.

use std::sync::Arc;
use std::time::Duration;

use application::lake::{
    LakeAdmin, LakeCredentialKind, LakeError, LakeGrant, LakeHealth, LakeKeys, ManagedPolicy,
    MoveInventory, MoveKeys, MoveReplication, MoveSettle, MoveSettled, PoolRef, PoolState,
    PoolsReload, PoolsReloaded, PoolsState, Rebalance, ReplicaTarget, ReplicationState,
    ReplicationSync, RetentionRules, SessionPolicy, WarehouseMade,
};
use async_trait::async_trait;
use auth_gateway::{Lake, LakeRootKeyStore};
use contracts::lake_admin::{self as wire, headers, paths};
use serde::de::DeserializeOwned;
use serde_json::Value;

/// The role an adapter's certificate carries, unless said otherwise.
pub const ADAPTER_ROLE: &str = "lake";

/// How many times a call is made at most.
const ATTEMPTS: u32 = 3;

/// How long a call of the move into pools may take (core decision 0110).
const MOVE_TIMEOUT: Duration = Duration::from_secs(600);

/// The headers of one call: a name and its value.
type Headers = Vec<(&'static str, String)>;

/// A client of one adapter.
#[derive(Clone)]
pub struct LakeAdminClient {
    base: String,
    http: reqwest::Client,
    pause: Duration,
    roles: Vec<&'static str>,
    root_keys: Option<Arc<dyn LakeRootKeyStore>>,
}

impl std::fmt::Debug for LakeAdminClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LakeAdminClient")
            .field("base", &self.base)
            .field("roles", &self.roles)
            .finish_non_exhaustive()
    }
}

impl LakeAdminClient {
    /// The adapter at `base` (`https://host:port`), trusting `ca_pem`
    /// alone, presenting `identity_pem` (the core server's certificate,
    /// then its key).
    pub fn new(base: &str, ca_pem: &str, identity_pem: &str) -> Result<Self, String> {
        let ca = reqwest::Certificate::from_pem(ca_pem.as_bytes()).map_err(|e| e.to_string())?;
        let identity =
            reqwest::Identity::from_pem(identity_pem.as_bytes()).map_err(|e| e.to_string())?;
        let http = reqwest::Client::builder()
            .use_rustls_tls()
            .tls_built_in_root_certs(false)
            .add_root_certificate(ca)
            .identity(identity)
            .tls_info(true)
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            base: base.trim_end_matches('/').to_string(),
            http,
            pause: Duration::from_millis(500),
            roles: vec![ADAPTER_ROLE],
            root_keys: None,
        })
    }

    /// The same client, accepting an adapter of `role` instead.
    pub fn accepting(mut self, role: &'static str) -> Self {
        self.roles = vec![role];
        self
    }

    /// The same client, accepting an adapter of any of `roles`: under DRBD
    /// the main lake's name leads to whichever machine holds the lake, a
    /// `lake` or a `lake-replica` one.
    pub fn accepting_any(mut self, roles: &[&'static str]) -> Self {
        self.roles = roles.to_vec();
        self
    }

    /// The same client, sending the replica's root keys from `source` to
    /// replicate.
    pub fn with_root_keys(mut self, source: Arc<dyn LakeRootKeyStore>) -> Self {
        self.root_keys = Some(source);
        self
    }

    /// `GET /about`: the protocol versions the adapter serves, and what it
    /// is.
    pub async fn about(&self) -> Result<wire::About, LakeError> {
        self.typed("GET", &paths::about(), None, &Vec::new()).await
    }

    /// The replica's root keys, as their header; none without a store.
    async fn replica_root_keys(&self) -> Result<Headers, LakeError> {
        let Some(source) = &self.root_keys else {
            return Ok(Vec::new());
        };
        let root = source.keys(&Lake::Replica).await;
        let root = root.map_err(|e| LakeError::Unavailable(format!("the root keys: {e}")))?;
        let keys = wire::Credentials {
            access_key: root.access_key,
            secret_key: root.secret_key,
        };
        Ok(vec![(headers::REPLICA_ROOT_KEYS, headers::encode(&keys))])
    }

    /// The same client, pausing `pause` between attempts (tests).
    pub fn pausing(mut self, pause: Duration) -> Self {
        self.pause = pause;
        self
    }

    /// `method path` with `body`, tried again while the error may pass;
    /// the answer's body, `Null` when empty.
    async fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        headers: &Headers,
    ) -> Result<Value, LakeError> {
        let mut attempt = 1;
        loop {
            match self.once(method, path, body.as_ref(), headers).await {
                Err(e) if e.retryable() && attempt < ATTEMPTS => {
                    tracing::warn!(method, path, attempt, error = %e, "lake-admin: trying again");
                    tokio::time::sleep(self.pause * attempt).await;
                    attempt += 1;
                }
                other => return other,
            }
        }
    }

    async fn once(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        headers: &Headers,
    ) -> Result<Value, LakeError> {
        let what = format!("{method} {path}");
        let verb = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|e| LakeError::Invalid(format!("{what}: {e}")))?;
        let mut request = self.http.request(verb, format!("{}{path}", self.base));
        if path.contains("/move/") || path.contains("/layers/") || path.ends_with("/pools/reload") {
            // A whole lake listed or its tables registered, every table of
            // a layers bucket visited, or the lake's pools switched in place
            // (RustFS waits for every node): longer than a provisioning call.
            request = request.timeout(MOVE_TIMEOUT);
        }
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request
            .send()
            .await
            .map_err(|e| LakeError::Unavailable(format!("{what}: {}", short(&e))))?;
        if !is_role(&response, &self.roles) {
            return Err(LakeError::Refused(format!(
                "{what}: not an adapter's certificate"
            )));
        }
        let status = response.status().as_u16();
        let text = response
            .text()
            .await
            .map_err(|e| LakeError::Unavailable(format!("{what}: {}", short(&e))))?;
        answer(&what, status, &text)
    }

    async fn typed<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        headers: &Headers,
    ) -> Result<T, LakeError> {
        let value = self.call(method, path, body, headers).await?;
        serde_json::from_value(value).map_err(|e| {
            LakeError::Lake(format!(
                "{method} {path}: an answer not of the protocol: {e}"
            ))
        })
    }
}

/// What an answer of `status` with `text` means: the body on 2xx, else
/// the protocol's error (or `lake` if the body is not its shape).
fn answer(what: &str, status: u16, text: &str) -> Result<Value, LakeError> {
    if (200..300).contains(&status) {
        return if text.trim().is_empty() {
            Ok(Value::Null)
        } else {
            serde_json::from_str(text).map_err(|_| LakeError::Lake(format!("{what}: not JSON")))
        };
    }
    match serde_json::from_str::<wire::ErrorBody>(text) {
        Ok(body) => Err(LakeError::from(body)),
        Err(_) if status == 503 => Err(LakeError::Unavailable(format!("{what}: {status}"))),
        Err(_) => Err(LakeError::Lake(format!("{what}: {status}"))),
    }
}

/// Whether the peer presented a certificate of one of `roles`.
fn is_role(response: &reqwest::Response, roles: &[&'static str]) -> bool {
    let Some(info) = response.extensions().get::<reqwest::tls::TlsInfo>() else {
        return false;
    };
    let Some(der) = info.peer_certificate() else {
        return false;
    };
    let Ok((_, cert)) = x509_parser::parse_x509_certificate(der) else {
        return false;
    };
    let ou = cert.subject().iter_organizational_unit().next();
    ou.and_then(|r| r.as_str().ok())
        .is_some_and(|ou| roles.contains(&ou))
}

/// An error's text without its source chain's details (no URL query).
fn short(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "timed out".into()
    } else if e.is_connect() {
        "no connection".into()
    } else {
        "the request failed".into()
    }
}

fn to_value<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

#[async_trait]
impl LakeAdmin for LakeAdminClient {
    async fn ensure_warehouse(
        &self,
        name: &str,
        rules: &RetentionRules,
    ) -> Result<WarehouseMade, LakeError> {
        let body = to_value(&wire::RetentionRules::from(rules));
        let made: wire::WarehouseOutcome = self
            .typed("PUT", &paths::warehouse(name), Some(body), &Vec::new())
            .await?;
        Ok(made.into())
    }

    async fn replicate(
        &self,
        name: &str,
        replica: &ReplicaTarget,
    ) -> Result<ReplicationState, LakeError> {
        let body = to_value(&wire::ReplicaTarget::from(replica));
        let keys = self.replica_root_keys().await?;
        let state: wire::ReplicationState = self
            .typed("PUT", &paths::replication(name), Some(body), &keys)
            .await?;
        Ok(state.into())
    }

    async fn replication(&self, name: &str) -> Result<ReplicationSync, LakeError> {
        let sync: wire::ReplicationSync = self
            .typed("GET", &paths::replication(name), None, &Vec::new())
            .await?;
        Ok(sync.into())
    }

    async fn set_managed_policies(&self, policies: &[ManagedPolicy]) -> Result<(), LakeError> {
        let body = to_value(&wire::ManagedPolicies {
            policies: policies.iter().map(Into::into).collect(),
        });
        self.call("PUT", &paths::managed_policies(), Some(body), &Vec::new())
            .await
            .map(|_| ())
    }

    async fn session_policy(&self, grant: &LakeGrant) -> Result<SessionPolicy, LakeError> {
        let policy: wire::SessionPolicy = self
            .typed(
                "POST",
                &paths::session_policy(),
                Some(to_value(grant)),
                &Vec::new(),
            )
            .await?;
        Ok(policy.into())
    }

    async fn ensure_credentials(
        &self,
        kind: LakeCredentialKind,
        held: Option<&LakeKeys>,
    ) -> Result<LakeKeys, LakeError> {
        let request = wire::CredentialsRequest {
            held: held.map(wire::Credentials::from),
            with: None,
        };
        let path = paths::credentials(wire::CredentialKind::from(kind));
        let body = Some(to_value(&request));
        let keys: wire::Credentials = self.typed("PUT", &path, body, &Vec::new()).await?;
        Ok(keys.into())
    }

    async fn health(&self) -> Result<LakeHealth, LakeError> {
        let health: wire::Health = self
            .typed("GET", &paths::health(), None, &Vec::new())
            .await?;
        health.try_into()
    }

    async fn ensure_store(&self, bucket: &str) -> Result<WarehouseMade, LakeError> {
        let body = to_value(&wire::StoreRules {});
        let made: wire::StoreOutcome = self
            .typed("PUT", &paths::store(bucket), Some(body), &Vec::new())
            .await?;
        Ok(made.into())
    }

    async fn ensure_store_user(&self, bucket: &str, keys: &LakeKeys) -> Result<(), LakeError> {
        let request = wire::StoreCredentialsRequest {
            bucket: bucket.to_string(),
            held: wire::Credentials::from(keys),
        };
        let path = paths::store_credentials();
        let _: wire::Credentials = self
            .typed("PUT", &path, Some(to_value(&request)), &Vec::new())
            .await?;
        Ok(())
    }

    async fn pools_state(&self) -> Result<PoolsState, LakeError> {
        let path = wire::pools_state_path();
        self.typed("GET", &path, None, &Vec::new()).await
    }

    async fn reload_pools(&self, pools: &PoolsReload) -> Result<PoolsReloaded, LakeError> {
        let path = wire::pools_reload_path();
        self.typed("POST", &path, Some(to_value(pools)), &Vec::new())
            .await
    }

    async fn buckets(&self) -> Result<application::lake::Buckets, LakeError> {
        let path = wire::buckets_path();
        self.typed("GET", &path, None, &Vec::new()).await
    }

    async fn make_bucket(&self, bucket: &str) -> Result<bool, LakeError> {
        let path = wire::bucket_path(bucket);
        let made: wire::BucketMade = self.typed("PUT", &path, None, &Vec::new()).await?;
        Ok(made.made)
    }

    async fn file_events_target(
        &self,
        target: &wire::EventsTarget,
    ) -> Result<wire::EventsTargetState, LakeError> {
        let body = to_value(target);
        let path = wire::file_events_target_path();
        self.typed("PUT", &path, Some(body), &Vec::new()).await
    }

    async fn file_events_bucket(
        &self,
        bucket: &str,
        events: &wire::BucketEvents,
    ) -> Result<wire::BucketEvents, LakeError> {
        let body = to_value(events);
        let path = wire::file_events_bucket_path(bucket);
        self.typed("PUT", &path, Some(body), &Vec::new()).await
    }

    async fn set_data_buckets(
        &self,
        buckets: &[String],
        layers: &[String],
    ) -> Result<(), LakeError> {
        let body = to_value(&wire::DataBuckets {
            buckets: buckets.to_vec(),
            layers: layers.to_vec(),
        });
        let path = wire::data_buckets_path();
        let _: wire::DataBuckets = self.typed("PUT", &path, Some(body), &Vec::new()).await?;
        Ok(())
    }

    async fn set_layers(
        &self,
        bucket: &str,
        engine: &LakeKeys,
    ) -> Result<application::lake::LayersApplied, LakeError> {
        let body = to_value(&wire::LayersSetup {
            engine: wire::Credentials::from(engine),
        });
        self.typed("PUT", &wire::layers_path(bucket), Some(body), &Vec::new())
            .await
    }

    async fn layers_namespaces(&self, bucket: &str) -> Result<Vec<String>, LakeError> {
        let tables: wire::LayersTables = self
            .typed("GET", &wire::layers_tables_path(bucket), None, &Vec::new())
            .await?;
        Ok(tables.namespaces)
    }

    async fn drop_layers(&self, bucket: &str, access_key: &str) -> Result<(), LakeError> {
        if !access_key.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(LakeError::Invalid("not an access key".into()));
        }
        let path = format!("{}?access_key={access_key}", wire::layers_path(bucket));
        self.call("DELETE", &path, None, &Vec::new())
            .await
            .map(|_| ())
    }

    async fn decommission_pool(&self, pool: &PoolRef) -> Result<PoolState, LakeError> {
        let path = wire::pool_decommission_path();
        self.typed("POST", &path, Some(to_value(pool)), &Vec::new())
            .await
    }

    async fn cancel_pool_decommission(&self, pool: &PoolRef) -> Result<PoolState, LakeError> {
        let path = wire::pool_decommission_cancel_path();
        self.typed("POST", &path, Some(to_value(pool)), &Vec::new())
            .await
    }

    async fn move_inventory(&self) -> Result<MoveInventory, LakeError> {
        let path = wire::move_inventory_path();
        self.typed("GET", &path, None, &Vec::new()).await
    }

    async fn move_replication(&self, on: bool) -> Result<MoveReplication, LakeError> {
        let method = if on { "PUT" } else { "DELETE" };
        let path = wire::move_replication_path();
        self.typed(method, &path, None, &Vec::new()).await
    }

    async fn move_present(&self, keys: &MoveKeys) -> Result<MoveKeys, LakeError> {
        let path = wire::move_present_path();
        self.typed("POST", &path, Some(to_value(keys)), &Vec::new())
            .await
    }

    async fn move_settle(&self, settle: &MoveSettle) -> Result<MoveSettled, LakeError> {
        let path = wire::move_settle_path();
        self.typed("POST", &path, Some(to_value(settle)), &Vec::new())
            .await
    }

    async fn rebalance(&self, start: Option<bool>) -> Result<Rebalance, LakeError> {
        let (method, path) = match start {
            Some(true) => ("POST", wire::rebalance_start_path()),
            Some(false) => ("POST", wire::rebalance_stop_path()),
            None => ("GET", wire::rebalance_status_path()),
        };
        self.typed(method, &path, None, &Vec::new()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_error_code_is_read_as_the_protocol_says() {
        let codes = [
            ("invalid", 400, LakeError::Invalid("m".into())),
            ("refused", 403, LakeError::Refused("m".into())),
            ("unknown", 404, LakeError::Unknown("m".into())),
            ("conflict", 409, LakeError::Conflict("m".into())),
            ("lake", 502, LakeError::Lake("m".into())),
            ("unavailable", 503, LakeError::Unavailable("m".into())),
        ];
        for (code, status, expected) in codes {
            let retryable = matches!(code, "lake" | "unavailable");
            let body = format!(r#"{{"error":"m","code":"{code}","retryable":{retryable}}}"#);
            assert_eq!(answer("PUT x", status, &body), Err(expected));
        }
    }

    #[test]
    fn an_answer_not_of_the_protocol_is_the_lakes_fault() {
        assert!(matches!(
            answer("GET x", 500, "<html>"),
            Err(LakeError::Lake(_))
        ));
        assert!(matches!(
            answer("GET x", 503, ""),
            Err(LakeError::Unavailable(_))
        ));
        assert!(matches!(
            answer("GET x", 200, "nope"),
            Err(LakeError::Lake(_))
        ));
        assert_eq!(answer("PUT x", 204, ""), Ok(Value::Null));
    }
}
