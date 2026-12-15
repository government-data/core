//! The application VM's machine (0066, points 15 and 16): the installer,
//! on that VM where the CA's key is, makes it `approved` with the role
//! `app` and signs its first certificate on the spot, with no join token
//! and no person, as PostgreSQL needs a certificate before the API starts.
//! From then on its agent renews it as any machine's.
//!
//! The update agent's machine (decision 0003) is made the same way, with
//! the role `updater`: its certificate is the one it calls `/updater/v1/`
//! with on the internal entry point.
//!
//! An installer may run twice. A second run for the same name makes no
//! second machine: when the certificate already in the agent's directory is
//! the machine's (in use or next), nothing is done; otherwise one is signed
//! again for the same machine and recorded as the one in use, and the
//! certificates it replaces (the one in use and the next, while they have
//! not ended) are recorded revoked (sdk decision 0034, amendment of
//! 2026-12-10): a master restored from its copy on a new server signs its
//! machine and its agent again, and the lost server's must not pass the
//! gates that check certificates without the core either.

use std::time::SystemTime;

use auth_gateway::domain::machine::is_label;
use auth_gateway::{
    Machine, MachineRole, RevokedBefore, RevokedCertificate, SignedCertificate, SigningRefusal,
};
use domain::AuditEventType::{CertificateIssued, MachineApproved};

use super::{audit, done, MachinesService, Origin};

/// What the installer gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installed {
    /// The certificate held is the machine's already: nothing was done.
    Unchanged(Machine),
    /// A certificate signed now, in use from now on.
    Signed {
        machine: Machine,
        certificate: SignedCertificate,
        /// The CA's certificate, PEM.
        ca: String,
    },
}

/// Why the application VM's machine was not made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallError {
    /// The name is not lowercase letters, digits and hyphens, 1 to 63.
    InvalidName,
    /// A machine of another role that is not retired has the name.
    NameTaken,
    /// The signing request is not one the CA signs.
    InvalidRequest,
    /// The installation has no CA.
    Unavailable,
    Backend(String),
}

impl From<domain::RepositoryError> for InstallError {
    fn from(e: domain::RepositoryError) -> Self {
        Self::Backend(e.to_string())
    }
}

impl MachinesService {
    /// The application VM's machine `name`, role `app`, with the signing
    /// request `csr_pem` of the key its agent will keep. `held` is the
    /// serial of the certificate already in the agent's directory, if any.
    /// The machine is made `approved` if no machine has the name; the CA
    /// signs for `O=qd, OU=app, CN=<name>` for the role's term, and the
    /// serial is recorded as the one in use before anything is answered.
    pub async fn install_app(
        &self,
        name: &str,
        csr_pem: &str,
        held: Option<&str>,
        origin: &Origin,
    ) -> Result<Installed, InstallError> {
        self.install_on_the_spot(MachineRole::App, name, csr_pem, held, origin)
            .await
    }

    /// The update agent's machine `name`, role `updater` (decision 0003),
    /// made and signed as [`Self::install_app`] does, for `O=qd,
    /// OU=updater, CN=<name>`.
    pub async fn install_updater(
        &self,
        name: &str,
        csr_pem: &str,
        held: Option<&str>,
        origin: &Origin,
    ) -> Result<Installed, InstallError> {
        self.install_on_the_spot(MachineRole::Updater, name, csr_pem, held, origin)
            .await
    }

    /// A machine of a `role` that does not join, made `approved` with its
    /// certificate signed now.
    async fn install_on_the_spot(
        &self,
        role: MachineRole,
        name: &str,
        csr_pem: &str,
        held: Option<&str>,
        origin: &Origin,
    ) -> Result<Installed, InstallError> {
        let Some(signer) = self.signer.clone() else {
            return Err(InstallError::Unavailable);
        };
        if !is_label(name) {
            return Err(InstallError::InvalidName);
        }
        let machine = match self.registry.find_live(name).await? {
            Some(m) if m.role != role => return Err(InstallError::NameTaken),
            Some(m) if holds(&m, held) => return Ok(Installed::Unchanged(m)),
            found => found,
        };
        match signer.check(csr_pem, name) {
            Ok(()) => {}
            Err(SigningRefusal::Request(_)) => return Err(InstallError::InvalidRequest),
            Err(SigningRefusal::Failed(e)) => return Err(InstallError::Backend(e)),
        }
        let machine = match machine {
            Some(machine) => machine,
            None => self.create(name, role, origin).await?,
        };
        let signed = signer
            .sign(csr_pem, role, &machine.name, role.certificate_term())
            .map_err(|e| InstallError::Backend(format!("signing: {e:?}")))?;
        let serial = signed.serial.to_ascii_lowercase();
        let replaced = replaced(&machine, &serial, self.clock.now());
        // A machine that had a certificate: every one of it that starts
        // before the new one is revoked, also one these records never knew.
        let had = machine.cert_serial.is_some() || machine.cert_serial_next.is_some();
        let change = self
            .registry
            .record_certificate(&machine.id, &serial, signed.not_after)
            .await?;
        self.record_revoked(&replaced, origin).await?;
        if had {
            let before = RevokedBefore {
                machine_name: machine.name.clone(),
                role,
                before: signed.not_before,
                reason: "replaced".into(),
            };
            self.record_revoked_before(&before, origin).await?;
        }
        let machine = done(change).map_err(|e| InstallError::Backend(format!("{e:?}")))?;
        let event = audit::installed(&machine, CertificateIssued, origin, self.clock.now());
        self.record(event).await?;
        Ok(Installed::Signed {
            machine,
            certificate: SignedCertificate { serial, ..signed },
            ca: signer.ca_pem(),
        })
    }

    /// The machine made `approved`, audited as approved by the installer.
    async fn create(
        &self,
        name: &str,
        role: MachineRole,
        origin: &Origin,
    ) -> Result<Machine, InstallError> {
        let now = self.clock.now();
        let made = self.registry.create_approved(name, role, now).await?;
        let machine = made.ok_or(InstallError::NameTaken)?;
        self.record(audit::installed(&machine, MachineApproved, origin, now))
            .await?;
        Ok(machine)
    }
}

impl MachinesService {
    /// The certificates `revoked` recorded, each new one audited.
    async fn record_revoked(
        &self,
        revoked: &[RevokedCertificate],
        origin: &Origin,
    ) -> Result<(), InstallError> {
        if revoked.is_empty() {
            return Ok(());
        }
        let now = self.clock.now();
        let new = self.registry.revoke_certificates(revoked, now).await?;
        for (r, new) in revoked.iter().zip(new) {
            if new {
                let event = audit::revoked(&r.machine_name, &r.reason, &r.serial, origin, now);
                self.record(event).await?;
            }
        }
        Ok(())
    }

    /// The installer names certificates of this CA that must not pass any
    /// more (a restore: the lost master's agent certificate, which the
    /// recovery kit carries), each by its serial (hex, `:` allowed) for
    /// the machine `name`. A serial that is the machine's in use or next is
    /// refused: revoking it would lock the machine out. How many were new.
    pub async fn revoke_serials(
        &self,
        name: &str,
        serials: &[String],
        origin: &Origin,
    ) -> Result<usize, InstallError> {
        let Some(machine) = self.registry.find_live(name).await? else {
            return Err(InstallError::Backend(format!("no machine {name}")));
        };
        let mut revoked = Vec::new();
        for s in serials {
            let serial = normal_serial(s)
                .ok_or_else(|| InstallError::Backend(format!("{s:?} is not a serial in hex")))?;
            if holds(&machine, Some(&serial)) {
                return Err(InstallError::Backend(format!(
                    "{serial} is {name}'s certificate in use: not revoked"
                )));
            }
            revoked.push(RevokedCertificate {
                serial,
                machine_name: machine.name.clone(),
                role: machine.role,
                not_after: None,
                reason: "restored".into(),
            });
        }
        let now = self.clock.now();
        let new = self.registry.revoke_certificates(&revoked, now).await?;
        let mut count = 0;
        for (r, new) in revoked.iter().zip(new) {
            if new {
                count += 1;
                let event = audit::revoked(&r.machine_name, &r.reason, &r.serial, origin, now);
                self.record(event).await?;
            }
        }
        Ok(count)
    }

    /// The revoked certificates that have not ended: for the node agents,
    /// which keep the list for the gates.
    pub async fn revoked_certificates(&self) -> Result<Vec<RevokedCertificate>, InstallError> {
        Ok(self.registry.revoked_certificates(self.clock.now()).await?)
    }

    /// The machines whose certificates that start before a moment are
    /// revoked ([`RevokedBefore`]), while such a certificate may live: for
    /// the node agents, as [`Self::revoked_certificates`].
    pub async fn revoked_before(&self) -> Result<Vec<RevokedBefore>, InstallError> {
        Ok(self.registry.revoked_before(self.clock.now()).await?)
    }

    /// `revoked` recorded; audited when it moved.
    async fn record_revoked_before(
        &self,
        revoked: &RevokedBefore,
        origin: &Origin,
    ) -> Result<(), InstallError> {
        let now = self.clock.now();
        if self.registry.revoke_before(revoked, now).await? {
            let since = revoked
                .before
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let what = format!("before-{since}");
            let event = audit::revoked(&revoked.machine_name, &revoked.reason, &what, origin, now);
            self.record(event).await?;
        }
        Ok(())
    }
}

/// A serial in hex (`AB:CD…`, any case) as the machines' are kept:
/// lowercase, whole bytes, no leading zero byte.
pub fn normal_serial(text: &str) -> Option<String> {
    let digits: String = text
        .trim()
        .chars()
        .filter(|c| *c != ':')
        .collect::<String>()
        .to_ascii_lowercase();
    if digits.is_empty() || digits.len() > 128 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let padded = if digits.len() % 2 == 1 {
        format!("0{digits}")
    } else {
        digits
    };
    let mut s = padded.as_str();
    while s.len() > 2 && s.starts_with("00") {
        s = &s[2..];
    }
    (s != "00").then(|| s.to_string())
}

/// The certificates of `machine` that a new one, `new`, replaces: the one
/// in use and the next, while they have not ended at `now`.
fn replaced(machine: &Machine, new: &str, now: SystemTime) -> Vec<RevokedCertificate> {
    [
        (&machine.cert_serial, machine.cert_not_after),
        (&machine.cert_serial_next, machine.cert_not_after_next),
    ]
    .into_iter()
    .filter_map(|(serial, until)| {
        let serial = serial.as_deref()?.to_ascii_lowercase();
        let live = until.is_none_or(|u| u > now);
        (serial != new && live).then(|| RevokedCertificate {
            serial,
            machine_name: machine.name.clone(),
            role: machine.role,
            not_after: until,
            reason: "replaced".into(),
        })
    })
    .collect()
}

/// Whether `held` is the machine's certificate, in use or next.
fn holds(machine: &Machine, held: Option<&str>) -> bool {
    let Some(held) = held.map(str::to_ascii_lowercase) else {
        return false;
    };
    [&machine.cert_serial, &machine.cert_serial_next]
        .into_iter()
        .any(|s| s.as_deref() == Some(held.as_str()))
}
