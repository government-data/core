//! Whether a machine's certificate is the one it uses (decision 0066,
//! points 9 and 14): the one check both the machines' use cases
//! (`application::machines`, renewing) and the token endpoint (a machine's
//! token, point 6) make, so that they cannot drift apart.
//!
//! A certificate newer than the one a machine is recorded with is taken
//! back as its own (user's ruling of 2026-12-14, option A): a restore of a
//! database copied before the machine's last renewal brings back an older
//! serial, and every service of the machine presents the renewed one.
//! "Newer": it starts after the recorded one was signed. The recorded
//! certificate's own start is not kept, only its end; a machine's role
//! decides its term ([`crate::domain::CertificateTerm`]) and the CA ends a
//! certificate exactly that long after signing it, so the end less the
//! term is when the recorded one was signed, to the second. A presented
//! certificate starts five minutes before it was signed (the CA's clock
//! skew): one signed within five minutes after the recorded one is not
//! taken back, which no renewal (every 8 hours) comes near.

use std::time::SystemTime;

use crate::domain::machine::is_label;
use crate::domain::{
    Machine, MachineCertificate, MachineChange, MachineRegistry, MachineState, RepositoryError,
    MACHINE_ORGANIZATION,
};

/// A certificate taken back as a machine's own: the serial it was
/// recorded with, and the one it now uses. To audit (`certificate_adopted`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adoption {
    pub recorded: String,
    pub serial: String,
}

/// A machine whose certificate is accepted, and whether this acceptance
/// took the certificate back as its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    pub machine: Machine,
    pub adopted: Option<Adoption>,
}

impl Adoption {
    /// What the audit log keeps of it: `certificate_adopted`, the machine
    /// as the service account and the resource `machine/<name>`, the
    /// action `adopt:<recorded>:<serial>`.
    pub fn audit(
        &self,
        machine: &Machine,
        ip: String,
        user_agent: Option<String>,
        at: SystemTime,
    ) -> domain::NewActionAudit {
        domain::NewActionAudit {
            event_type: domain::AuditEventType::CertificateAdopted,
            admin_id: None,
            service_account: Some(machine.name.clone()),
            job_id: None,
            action: format!("adopt:{}:{}", self.recorded, self.serial),
            resource: format!("machine/{}", machine.name),
            ip,
            user_agent,
            occurred_at: at,
        }
    }
}

impl Accepted {
    fn plain(machine: Machine) -> Self {
        Self {
            machine,
            adopted: None,
        }
    }
}

/// How many times a machine is read again when another request changed
/// its certificate between this one's read and its adoption.
const ADOPT_TRIES: usize = 3;

/// The machine named in `presented`, if the certificate is accepted for it:
/// only when it is not retired and its serial is the one it uses or its
/// next one. The next one, first presented, becomes the one in use; the one
/// before it is still accepted for a few minutes (the machine's other
/// services read the renewed one at their own pace), then refused, as a
/// retired machine's is at once. A `pending` machine is accepted, as it has
/// a certificate; what it may do is the caller's to decide by its state.
///
/// A certificate of the machine's role that starts after the recorded one
/// was signed, not ended at `now`, and not revoked (its serial listed, or
/// it starts before the machine's `revoked_before` moment) is taken back
/// as the one in use ([`Adoption`]): a restore of an older database.
///
/// A machine's services present a renewed certificate at once, often
/// several at the same moment: when another request promoted or adopted it
/// between this one's read and its change, the machine is read again and
/// the serial accepted as the one now in use.
pub async fn accept_certificate(
    registry: &dyn MachineRegistry,
    presented: &MachineCertificate,
    now: SystemTime,
) -> Result<Option<Accepted>, RepositoryError> {
    accept(registry, presented, now, true).await
}

/// [`accept_certificate`] without the previous one's grace: for renewing,
/// which only the certificate in use, the next one or a newer one may do
/// (a renewal from the one before would replace the next one its other
/// services are taking).
pub async fn accept_current_certificate(
    registry: &dyn MachineRegistry,
    presented: &MachineCertificate,
    now: SystemTime,
) -> Result<Option<Accepted>, RepositoryError> {
    accept(registry, presented, now, false).await
}

async fn accept(
    registry: &dyn MachineRegistry,
    presented: &MachineCertificate,
    now: SystemTime,
    previous_too: bool,
) -> Result<Option<Accepted>, RepositoryError> {
    let machine_name = presented.common_name.as_deref().unwrap_or_default();
    let serial = presented.serial.as_str();
    if !is_label(machine_name) {
        return Ok(None);
    }
    let is = |s: &Option<String>| {
        s.as_deref()
            .is_some_and(|s| logging::serial::same(s, serial))
    };
    for _ in 0..ADOPT_TRIES {
        let Some(machine) = registry.find_live(machine_name).await? else {
            return Ok(None);
        };
        if machine.state == MachineState::Retired {
            return Ok(None);
        }
        if is(&machine.cert_serial) {
            return Ok(Some(Accepted::plain(machine)));
        }
        if let Some(next) = machine
            .cert_serial_next
            .clone()
            .filter(|_| is(&machine.cert_serial_next))
        {
            if let MachineChange::Done(machine) = registry
                .promote_next_certificate(&machine.id, &next)
                .await?
            {
                return Ok(Some(Accepted::plain(*machine)));
            }
            return Ok(registry
                .find_live(machine_name)
                .await?
                .filter(|m| m.id == machine.id && m.state != MachineState::Retired)
                .filter(|m| is(&m.cert_serial))
                .map(Accepted::plain));
        }
        if previous_too
            && registry
                .previous_certificate_in_grace(&machine.id, serial)
                .await?
        {
            return Ok(Some(Accepted::plain(machine)));
        }
        let Some(recorded) = newer_than_recorded(&machine, presented, now) else {
            return Ok(None);
        };
        if revoked(registry, &machine, presented, now).await? {
            return Ok(None);
        }
        let serial =
            logging::serial::from_hex(serial).unwrap_or_else(|| serial.to_ascii_lowercase());
        if let Some(machine) = registry
            .adopt_certificate(&machine.id, &recorded, &serial, presented.not_after)
            .await?
        {
            let adopted = Some(Adoption { recorded, serial });
            return Ok(Some(Accepted { machine, adopted }));
        }
        // Another request changed the machine's certificate first: read
        // it again (it may now be this one, or a newer one).
    }
    Ok(None)
}

/// The serial `machine` is recorded with, if `presented` may be taken back
/// in its place: `O=qd`, `OU` the machine's role, a serial of hex digits,
/// not ended at `now`, and starting after the recorded one was signed (its
/// end less its role's term). `None` without a recorded certificate.
fn newer_than_recorded(
    machine: &Machine,
    presented: &MachineCertificate,
    now: SystemTime,
) -> Option<String> {
    let recorded = machine.cert_serial.clone()?;
    let recorded_end = machine.cert_not_after?;
    let ours = presented.organization.as_deref() == Some(MACHINE_ORGANIZATION)
        && presented.unit.as_deref() == Some(machine.role.as_str())
        && (2..=64).contains(&presented.serial.len())
        && presented.serial.bytes().all(|b| b.is_ascii_hexdigit());
    if !ours || presented.not_after <= now {
        return None;
    }
    let recorded_signed = recorded_end.checked_sub(machine.role.certificate_term().length())?;
    (presented.not_before > recorded_signed).then_some(recorded)
}

/// Whether `presented` is revoked for `machine`: its serial listed, or it
/// starts before the moment the machine's earlier certificates are revoked
/// (a machine signed again on the spot: a restored master's, whose lost
/// predecessor's renewals must stay out).
async fn revoked(
    registry: &dyn MachineRegistry,
    machine: &Machine,
    presented: &MachineCertificate,
    now: SystemTime,
) -> Result<bool, RepositoryError> {
    let serial = presented.serial.as_str();
    if registry
        .revoked_certificates(now)
        .await?
        .iter()
        .any(|r| logging::serial::same(&r.serial, serial))
    {
        return Ok(true);
    }
    Ok(registry.revoked_before(now).await?.iter().any(|r| {
        r.role == machine.role && r.machine_name == machine.name && presented.not_before < r.before
    }))
}
