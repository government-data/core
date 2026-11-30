//! A joined machine asks for the registry's pull token (quality-sdk
//! decision 0013): known by its certificate, which must be of an approved
//! machine that is not retired. The role is the certificate's; which
//! images it gets is the installed modules' ([`crate::UpdatesService::registry_grant`]).
//! Every call is audited as a machine call, never with the token.

use auth_gateway::{Machine, MachineCertificate, MachineState, MACHINE_ORGANIZATION};
use domain::AuditEventType::{CertificateRefused, CredentialsIssued};

use super::calling::Acceptance;
use super::{audit, MachinesError, MachinesService, Origin};

/// How a machine's call for the registry token ended, for the audit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryOutcome {
    /// It got the token and its role's images.
    Granted,
    /// No installed module declares its role.
    NoSuchRole,
    /// No token held: it asks again later.
    NoToken,
}

/// Who asks for the registry token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryCaller {
    /// An approved machine, with its certificate in use naming its role.
    Approved(Box<Machine>),
    /// A machine still waiting for a person, with its certificate in use
    /// naming its role: it asks again soon, as it may be approved any time.
    Pending,
    /// Anything else: not a machine's certificate, not the one in use,
    /// another role's, a draining or retired machine.
    Refused,
}

impl MachinesService {
    /// Who `presented` is for the registry token; anything but an approved
    /// machine is audited as a refusal.
    pub async fn registry_caller(
        &self,
        presented: &MachineCertificate,
        origin: &Origin,
    ) -> Result<RegistryCaller, MachinesError> {
        let name = presented.common_name.as_deref().unwrap_or_default();
        let found = if presented.organization.as_deref() == Some(MACHINE_ORGANIZATION) {
            match self.accepts(name, &presented.serial).await? {
                Acceptance::Accepted(machine)
                    if presented.unit.as_deref() == Some(machine.role.as_str()) =>
                {
                    match machine.state {
                        MachineState::Approved => RegistryCaller::Approved(machine),
                        MachineState::Pending => RegistryCaller::Pending,
                        _ => RegistryCaller::Refused,
                    }
                }
                _ => RegistryCaller::Refused,
            }
        } else {
            RegistryCaller::Refused
        };
        if !matches!(found, RegistryCaller::Approved(_)) {
            let event = audit::machine_call(
                CertificateRefused,
                Some(name).filter(|n| !n.is_empty()),
                "registry:certificate".into(),
                origin,
                self.clock.now(),
            );
            if let Err(e) = self.record(event).await {
                tracing::warn!("registry: the refusal could not be audited: {e}");
            }
        }
        Ok(found)
    }

    /// Record how `machine`'s call for the registry token ended:
    /// `registry:<role>` (given), `registry:<role>:no-role` or
    /// `registry:<role>:no-token`, on `machine/<name>`.
    pub async fn registry_called(
        &self,
        machine: &Machine,
        outcome: RegistryOutcome,
        origin: &Origin,
    ) -> Result<(), MachinesError> {
        let role = machine.role.as_str();
        let (event_type, action) = match outcome {
            RegistryOutcome::Granted => (CredentialsIssued, format!("registry:{role}")),
            RegistryOutcome::NoSuchRole => (CertificateRefused, format!("registry:{role}:no-role")),
            RegistryOutcome::NoToken => (CertificateRefused, format!("registry:{role}:no-token")),
        };
        let event = audit::machine_call(
            event_type,
            Some(&machine.name),
            action,
            origin,
            self.clock.now(),
        );
        Ok(self.record(event).await?)
    }
}
