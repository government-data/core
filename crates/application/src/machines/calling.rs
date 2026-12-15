//! Which machine calls a route that is not for renewing: known by the
//! certificate Traefik's internal entry point verified (0066, point 5), for
//! a route that serves one role (Dolt's hold, the lake's gate), and
//! whether a certificate is the one its machine uses (point 14).

use std::time::SystemTime;

use auth_gateway::app::machines::{accept_certificate, accept_current_certificate, Accepted};
use auth_gateway::{Machine, MachineCertificate, MachineRole, MACHINE_ORGANIZATION};

use super::{audit, MachinesError, MachinesService, Origin};

/// Whether a machine's certificate is the one it uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Acceptance {
    /// The machine is not retired and the serial is its own. It may be
    /// `pending`: it has a certificate but must not be given jobs.
    Accepted(Box<Machine>),
    /// Unknown, retired, or a serial that is not the one in use.
    Refused,
}

impl MachinesService {
    /// The machine of `presented` if it is of `role` and may work: `O=qd`,
    /// its `OU` the role, accepted ([`Self::accepts`]: not retired, the
    /// serial in use or the next one, which becomes the one in use) and
    /// approved or draining, as for a token (point 6). `None` for anything
    /// else: a pending machine has a certificate but must not work yet.
    pub async fn caller(
        &self,
        presented: &MachineCertificate,
        role: MachineRole,
    ) -> Result<Option<Machine>, MachinesError> {
        if presented.organization.as_deref() != Some(MACHINE_ORGANIZATION)
            || presented.unit.as_deref() != Some(role.as_str())
        {
            return Ok(None);
        }
        Ok(match self.accepts(presented).await? {
            Acceptance::Accepted(machine)
                if machine.role == role && machine.state.gets_tokens() =>
            {
                Some(*machine)
            }
            _ => None,
        })
    }

    /// Record what `machine`, the update agent, did or had done to
    /// `module` (quality-sdk decision 0009): `detail` says its version, the
    /// outcome and, on failure, the step and the error, and never a secret.
    pub async fn module_event(
        &self,
        event_type: domain::AuditEventType,
        machine: &Machine,
        module: &str,
        detail: String,
        origin: &Origin,
    ) -> Result<(), MachinesError> {
        let event = audit::module_event(
            event_type,
            machine,
            module,
            detail,
            origin,
            self.clock.now(),
        );
        Ok(self.record(event).await?)
    }

    /// Record that `machine`, the update agent, asked for an update now for
    /// a person on the server (decision 0086).
    pub async fn update_requested(
        &self,
        machine: &Machine,
        origin: &Origin,
    ) -> Result<(), MachinesError> {
        let event = audit::update_requested(machine, origin, self.clock.now());
        Ok(self.record(event).await?)
    }

    /// Whether the certificate `presented` is accepted for the machine it
    /// names: only when the machine is not retired and the serial is the
    /// one it uses or its next one (0066, point 14). The next one, first
    /// presented, becomes the one in use, and the one before it is refused
    /// from then on (after its few minutes of grace), as a retired
    /// machine's is at once (point 9). One newer than the recorded one, of
    /// the machine's role and not revoked, is taken back as the one in use
    /// and audited `certificate_adopted` (a restore of an older database,
    /// user's ruling of 2026-12-14). A `pending` machine is accepted, as it
    /// has a certificate, but must not be given jobs: the caller tells
    /// pending from approved by the machine's state.
    /// The check is `auth_gateway`'s, shared with the token endpoint.
    pub async fn accepts(
        &self,
        presented: &MachineCertificate,
    ) -> Result<Acceptance, MachinesError> {
        let now = self.clock.now();
        let accepted = accept_certificate(self.registry.as_ref(), presented, now).await?;
        Ok(self.accepted(accepted, now).await)
    }

    /// [`Self::accepts`] without the previous certificate's grace: the
    /// one in use, the next one or a newer one only (renewing).
    pub async fn accepts_current(
        &self,
        presented: &MachineCertificate,
    ) -> Result<Acceptance, MachinesError> {
        let now = self.clock.now();
        let accepted = accept_current_certificate(self.registry.as_ref(), presented, now).await?;
        Ok(self.accepted(accepted, now).await)
    }

    /// The acceptance of `accepted`, its adoption audited: a failure to
    /// audit is logged, as the certificate is the machine's already.
    async fn accepted(&self, accepted: Option<Accepted>, now: SystemTime) -> Acceptance {
        let Some(accepted) = accepted else {
            return Acceptance::Refused;
        };
        if let Some(adoption) = &accepted.adopted {
            let machine = &accepted.machine;
            tracing::info!(
                machine = %machine.name,
                recorded = %adoption.recorded,
                serial = %adoption.serial,
                "a machine's newer certificate taken back as its own"
            );
            let event = adoption.audit(machine, String::new(), None, now);
            if let Err(e) = self.record(event).await {
                tracing::warn!(machine = %machine.name, error = %e, "a certificate taken back was not audited");
            }
        }
        Acceptance::Accepted(Box::new(accepted.machine))
    }
}
