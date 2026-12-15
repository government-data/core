//! Renewals asked by a person on the master (`qd renew`, 2026-12-11): the
//! update agent asks the core to have machines renew their certificate
//! now; each machine's node agent sees it in its next answer of the core
//! (a joined machine's `role-state`, the master's node's `revoked`), at
//! most a minute later, and renews at once. The renewal clears it.
//!
//! A machine whose certificate before its last renewal is still in its
//! grace (decision 0066, point 14, amended 2026-12-11) is not asked: a
//! second renewal would drop that certificate while its services may still
//! present it. A request not taken within [`RENEW_REQUEST_LIFETIME`] (the
//! machine was down) is no longer handed: it would renew hours later,
//! unasked.

use std::collections::HashMap;
use std::time::{Duration, UNIX_EPOCH};

use auth_gateway::{Machine, MachineRole, MachineState, RenewalStand};

use super::{MachinesError, MachinesService};

/// How long a renewal asked is handed to its machine.
pub const RENEW_REQUEST_LIFETIME: Duration = Duration::from_secs(30 * 60);

/// Whether a person may ask `machine` to renew through the core: approved,
/// and with a node agent that asks the core every minute (the master's
/// node and the joined machines'). The update agent renews its own.
pub fn renewal_followed(machine: &Machine) -> bool {
    machine.state == MachineState::Approved && machine.role != MachineRole::Updater
}

impl MachinesService {
    /// The machines with a renewal asked or a certificate in its grace, by
    /// machine id.
    pub async fn renewal_stands(&self) -> Result<HashMap<String, RenewalStand>, MachinesError> {
        let now = self.clock.now();
        let all = self.registry.renewal_stands(now).await?;
        Ok(all
            .into_iter()
            .map(|s| (s.machine.as_str().to_string(), s))
            .collect())
    }

    /// Ask `machines` to renew now ([`renewal_followed`] ones only).
    pub async fn request_renewals(&self, machines: &[Machine]) -> Result<(), MachinesError> {
        let ids: Vec<_> = machines
            .iter()
            .filter(|m| renewal_followed(m))
            .map(|m| m.id.clone())
            .collect();
        if ids.is_empty() {
            return Ok(());
        }
        let now = self.clock.now();
        self.registry.request_renewals(&ids, now).await?;
        tracing::info!(machines = ids.len(), "certificate renewals asked");
        Ok(())
    }

    /// The renewal asked of `machine` and not done, as the Unix seconds it
    /// was asked at (what its node agent keeps to renew once); `None` when
    /// none, or when it was asked over [`RENEW_REQUEST_LIFETIME`] ago.
    pub async fn renewal_asked(&self, machine: &Machine) -> Result<Option<u64>, MachinesError> {
        let now = self.clock.now();
        let stands = self.registry.renewal_stands(now).await?;
        Ok(stands
            .into_iter()
            .find(|s| s.machine == machine.id)
            .and_then(|s| s.requested_at)
            .filter(|at| now.duration_since(*at).unwrap_or_default() <= RENEW_REQUEST_LIFETIME)
            .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs()))
    }
}
