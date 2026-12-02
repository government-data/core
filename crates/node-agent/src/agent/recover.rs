//! An expired certificate recovered (core decision 0099): the internal
//! entry point refuses it at the handshake, so the agent asks the public
//! one, proving with the old key that it is this machine. A refusal is not
//! the end: it logs why, in a class, and tries again with the backoff, as
//! a person may yet mend it (approve it back, or the API comes back).

use crate::api::{CallError, MachineApi, Recovery};
use crate::cert::{self, Credentials, Request};
use crate::ports::{Clock, Commands, Renewal};
use crate::recover;

use super::{human, Agent, Fatal};

impl<A: MachineApi, C: Clock, R: Commands> Agent<A, C, R> {
    /// Recovers the certificate in use, which ended, into the next one and
    /// takes it at once.
    pub(super) async fn recover(&mut self) -> Result<(), Fatal> {
        if self.settings.public_url.is_none() {
            return Err(Fatal::Ended);
        }
        let (Some(old), Some(ca)) = (self.store.current()?, self.store.ca()?) else {
            return Err(Fatal::Settings(
                "recovering needs machine.pem and ca.crt".into(),
            ));
        };
        let name = recover::common_name(&old.cert_pem)
            .or_else(|| self.settings.name.clone())
            .unwrap_or_default();
        let request = cert::new_request(&name).map_err(Fatal::Answer)?;
        let issued = match self.ask_recovery(&old, &ca, &request, &name).await {
            Ok(issued) => issued,
            Err(e) => {
                let how = if e == CallError::Refused {
                    Renewal::RecoveryRefused
                } else {
                    Renewal::RecoveryFailed
                };
                self.renewals.renewed(how);
                self.failed_recovery(&e);
                return Ok(());
            }
        };
        let kept = self.keep(&request, &issued, &ca);
        let how = if kept.is_ok() {
            Renewal::Recovered
        } else {
            Renewal::RecoveryFailed
        };
        self.renewals.renewed(how);
        let lasts = human(kept?.lifetime());
        tracing::info!(serial = %issued.serial, state = %issued.state, lasts = %lasts, "recovered");
        self.succeeded();
        self.promote().await
    }

    async fn ask_recovery(
        &self,
        old: &Credentials,
        ca: &str,
        request: &Request,
        name: &str,
    ) -> Result<crate::api::Issued, CallError> {
        let nonce = self.api.recover_nonce(ca).await?;
        let proof =
            recover::proof(old, &nonce, &request.csr_pem, name).map_err(CallError::Local)?;
        let recovery = Recovery {
            certificate: old.cert_pem.clone(),
            csr: request.csr_pem.clone(),
            nonce,
            proof,
        };
        self.api.recover(ca, &recovery).await
    }

    /// Every failure of a recovery waits its backoff, a refusal too: never
    /// a loop without a pause, never a stop while a person may mend it.
    fn failed_recovery(&mut self, e: &CallError) {
        self.failures = self.failures.saturating_add(1);
        let mut wait = crate::plan::backoff(self.failures);
        if let CallError::TooMany(after) = e {
            wait = wait.max(*after);
        }
        self.call_at = self.clock.now() + wait;
        tracing::warn!(
            attempt = self.failures,
            reason = reason(e),
            retry_in = %human(wait),
            "the expired certificate was not recovered: {e}"
        );
    }
}

/// The class of why a recovery failed, for the log.
fn reason(e: &CallError) -> &'static str {
    match e {
        CallError::Refused => "refused",
        CallError::NameTaken | CallError::Rejected(_) => "rejected",
        CallError::TooMany(_) => "rate-limited",
        CallError::Unavailable(_) => "unavailable",
        CallError::Network(_) => "network",
        CallError::Local(_) => "local",
    }
}
