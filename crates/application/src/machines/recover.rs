//! An expired machine recovers its certificate (decision 0099). A machine
//! that was off for more than its certificate's day cannot renew: the
//! internal entry point refuses the certificate at the handshake. On the
//! public entry point it sends its last certificate, the signing request of
//! a new key and a proof made with the old key over a nonce of the server,
//! the request's digest and its name; the API checks all of it and signs as
//! a renewal does.
//!
//! Every attempt is audited, accepted (`certificate_issued`,
//! `recover:<role>`) or refused (`certificate_refused`, `recover:<reason>`);
//! the caller gets one refusal whatever the check that failed.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use auth_gateway::domain::machine::is_label;
use auth_gateway::{MachineRole, SigningRefusal, MACHINE_ORGANIZATION};
use base64::Engine as _;
use sha2::{Digest, Sha256};

use super::{audit, done, Acceptance, MachinesError, MachinesService, Origin, Renewed};

/// How long a nonce can be used, once.
pub const RECOVER_NONCE_TTL: Duration = Duration::from_secs(60);
/// How long after it expired a certificate may still recover, unless set.
pub const DEFAULT_RECOVER_GRACE: Duration = Duration::from_secs(30 * 24 * 3600);
/// The most that can be set.
pub const MAX_RECOVER_GRACE: Duration = Duration::from_secs(90 * 24 * 3600);
/// The most nonces outstanding at once; past it, none is given until some
/// end.
const MAX_NONCES: usize = 4096;
/// What the proof's message starts with: its form, versioned.
const PROOF_CONTEXT: &str = "qd-recover-v1";

/// The message a recovering machine signs with its old key: the context,
/// the nonce, the SHA-256 (lowercase hex) of the signing request exactly as
/// sent, and the machine's name, one per line.
pub fn recovery_message(nonce: &str, csr_pem: &str, name: &str) -> Vec<u8> {
    let digest: String = Sha256::digest(csr_pem.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{PROOF_CONTEXT}\n{nonce}\n{digest}\n{name}").into_bytes()
}

/// What a recovering machine sends.
#[derive(Clone)]
pub struct RecoverRequest {
    /// Its last certificate, PEM, expired.
    pub certificate: String,
    /// The signing request of its new key, PEM.
    pub csr: String,
    /// The nonce it was given.
    pub nonce: String,
    /// [`recovery_message`] signed with the old certificate's key, base64.
    pub proof: String,
}

impl std::fmt::Debug for RecoverRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecoverRequest").finish_non_exhaustive()
    }
}

/// Why a machine did not recover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoverError {
    /// Any check failed: one answer for all of them.
    Refused,
    /// Too many nonces outstanding: try again later.
    Busy,
    /// The installation has no CA.
    Unavailable,
    Backend(String),
}

impl From<MachinesError> for RecoverError {
    fn from(e: MachinesError) -> Self {
        match e {
            MachinesError::Backend(e) => Self::Backend(e),
            MachinesError::Unavailable => Self::Unavailable,
            _ => Self::Refused,
        }
    }
}

/// The nonces given and not used yet, and the grace; shared by every clone
/// of the service.
#[derive(Debug)]
pub(super) struct Recovery {
    nonces: Mutex<HashMap<String, SystemTime>>,
    grace: Duration,
}

impl Default for Recovery {
    fn default() -> Self {
        Self::new(DEFAULT_RECOVER_GRACE)
    }
}

impl Recovery {
    pub(super) fn new(grace: Duration) -> Self {
        Self {
            nonces: Mutex::default(),
            grace: grace.min(MAX_RECOVER_GRACE),
        }
    }

    /// Keeps `nonce` until `until`, the ended ones dropped first; `false`
    /// when too many are outstanding.
    fn keep(&self, nonce: String, now: SystemTime, until: SystemTime) -> bool {
        let mut nonces = self.nonces.lock().unwrap_or_else(|p| p.into_inner());
        nonces.retain(|_, ends| *ends > now);
        if nonces.len() >= MAX_NONCES {
            return false;
        }
        nonces.insert(nonce, until);
        true
    }

    /// Whether `nonce` was given and has not ended; used up either way.
    fn take(&self, nonce: &str, now: SystemTime) -> bool {
        let mut nonces = self.nonces.lock().unwrap_or_else(|p| p.into_inner());
        nonces.remove(nonce).is_some_and(|ends| ends > now)
    }
}

impl MachinesService {
    /// With how long after it expired a certificate may still recover; at
    /// most [`MAX_RECOVER_GRACE`].
    pub fn with_recover_grace(mut self, grace: Duration) -> Self {
        self.recovery = std::sync::Arc::new(Recovery::new(grace));
        self
    }

    /// A nonce for one recovery, for [`RECOVER_NONCE_TTL`].
    pub fn recover_nonce(&self) -> Result<String, RecoverError> {
        if self.signer.is_none() {
            return Err(RecoverError::Unavailable);
        }
        // 32 random bytes, base64url: a join token's randomness without its prefix.
        let token = self
            .mint
            .mint()
            .ok_or_else(|| RecoverError::Backend("no random bytes for a recovery nonce".into()))?;
        let nonce = token
            .trim_start_matches(auth_gateway::JOIN_TOKEN_PREFIX)
            .to_string();
        let now = self.clock.now();
        if !self
            .recovery
            .keep(nonce.clone(), now, now + RECOVER_NONCE_TTL)
        {
            return Err(RecoverError::Busy);
        }
        Ok(nonce)
    }

    /// The name in `cert_pem` if the CA signed it: what recovery is limited
    /// by, per machine.
    pub fn recovering_name(&self, cert_pem: &str) -> Option<String> {
        let read = self.signer.as_ref()?.issued(cert_pem)?;
        read.common_name.filter(|n| is_label(n))
    }

    /// A machine whose certificate expired gets a new one (decision 0099,
    /// point 2), when: the nonce is one given and not used; the CA signed
    /// the certificate; it expired, less than the grace ago; the proof
    /// verifies with its key; its serial is the machine's in use (or the
    /// next one, which renewing gave it: 0066, point 14); the machine is
    /// approved or draining; and the subject is the machine's. The new
    /// certificate is signed and recorded as a renewal's.
    pub async fn recover(
        &self,
        request: &RecoverRequest,
        origin: &Origin,
    ) -> Result<Renewed, RecoverError> {
        let Some(signer) = self.signer.clone() else {
            return Err(RecoverError::Unavailable);
        };
        let now = self.clock.now();
        let nonce_ok = self.recovery.take(&request.nonce, now);
        let Some(presented) = signer.issued(&request.certificate) else {
            return Err(self.recover_refused(None, "certificate", origin).await);
        };
        let name = presented.common_name.clone().unwrap_or_default();
        let refuse = |reason| self.recover_refused(Some(&name), reason, origin);
        if !nonce_ok {
            return Err(refuse("nonce").await);
        }
        let role = presented.unit.as_deref().and_then(MachineRole::parse);
        let Some(role) = role.filter(|_| {
            presented.organization.as_deref() == Some(MACHINE_ORGANIZATION) && is_label(&name)
        }) else {
            return Err(refuse("subject").await);
        };
        match now.duration_since(presented.not_after) {
            Err(_) => return Err(refuse("not-expired").await),
            Ok(ago) if ago >= self.recovery.grace => return Err(refuse("grace").await),
            Ok(_) => {}
        }
        let message = recovery_message(&request.nonce, &request.csr, &name);
        let proof = base64::engine::general_purpose::STANDARD.decode(request.proof.trim());
        if !proof.is_ok_and(|p| signer.proves(&request.certificate, &message, &p)) {
            return Err(refuse("proof").await);
        }
        // Without the previous certificate's grace (0051): once the new one
        // is used, the one it replaced recovers no more, as renewing.
        let machine = match self.accepts_current(&presented).await? {
            Acceptance::Accepted(machine) => *machine,
            Acceptance::Refused => return Err(refuse("serial").await),
        };
        if machine.role != role {
            return Err(refuse("subject").await);
        }
        if !machine.state.gets_tokens() {
            return Err(refuse("state").await);
        }
        match signer.check(&request.csr, &machine.name) {
            Ok(()) => {}
            Err(SigningRefusal::Request(_)) => return Err(refuse("invalid-request").await),
            Err(SigningRefusal::Failed(e)) => return Err(RecoverError::Backend(e)),
        }
        let signed = signer
            .sign(&request.csr, role, &machine.name, role.certificate_term())
            .map_err(|e| RecoverError::Backend(format!("signing: {e:?}")))?;
        let serial = signed.serial.to_ascii_lowercase();
        let change = self
            .registry
            .record_next_certificate(&machine.id, &serial, signed.not_after)
            .await
            .map_err(MachinesError::from)?;
        let machine = done(change)?;
        self.note_address(&machine, origin).await;
        self.record(audit::certificate_recovered(&machine, origin, now))
            .await
            .map_err(MachinesError::from)?;
        Ok(Renewed {
            machine,
            certificate: signed.pem,
            ca: signer.ca_pem(),
            serial,
            not_after: signed.not_after,
        })
    }

    /// A refused recovery is audited, and answered whether or not it could be.
    async fn recover_refused(
        &self,
        name: Option<&str>,
        reason: &str,
        origin: &Origin,
    ) -> RecoverError {
        let event = audit::recover_refused(name, reason, origin, self.clock.now());
        if let Err(e) = self.record(event).await {
            tracing::error!(error = %e, "a refused recovery could not be audited");
        }
        tracing::info!(machine = name.unwrap_or("-"), reason, "a recovery refused");
        RecoverError::Refused
    }
}
