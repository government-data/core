//! Whether a machine's certificate is the one it uses (decision 0066,
//! points 9 and 14): the one check both the machines' use cases
//! (`application::machines`, renewing) and the token endpoint (a machine's
//! token, point 6) make, so that they cannot drift apart.

use crate::domain::machine::is_label;
use crate::domain::{Machine, MachineChange, MachineRegistry, MachineState, RepositoryError};

/// The machine named `machine_name`, if the certificate `serial` (hex) is
/// accepted for it: only when it is not retired and `serial` is the one it
/// uses or its next one. The next one, first presented, becomes the one in
/// use; the one before it is still accepted for a few minutes (the
/// machine's other services read the renewed one at their own pace), then
/// refused, as a retired machine's is at once. A `pending` machine is accepted, as it has a
/// certificate; what it may do is the caller's to decide by its state.
///
/// A machine's services present a renewed certificate at once, often
/// several at the same moment: when another request promoted it between
/// this one's read and its promotion, the machine is read again and the
/// serial accepted as the one now in use.
pub async fn accept_certificate(
    registry: &dyn MachineRegistry,
    machine_name: &str,
    serial: &str,
) -> Result<Option<Machine>, RepositoryError> {
    accept(registry, machine_name, serial, true).await
}

/// [`accept_certificate`] without the previous one's grace: for renewing,
/// which only the certificate in use or the next one may do (a renewal
/// from the one before would replace the next one its other services are
/// taking).
pub async fn accept_current_certificate(
    registry: &dyn MachineRegistry,
    machine_name: &str,
    serial: &str,
) -> Result<Option<Machine>, RepositoryError> {
    accept(registry, machine_name, serial, false).await
}

async fn accept(
    registry: &dyn MachineRegistry,
    machine_name: &str,
    serial: &str,
    previous_too: bool,
) -> Result<Option<Machine>, RepositoryError> {
    if !is_label(machine_name) {
        return Ok(None);
    }
    let Some(machine) = registry.find_live(machine_name).await? else {
        return Ok(None);
    };
    let is = |s: &Option<String>| s.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(serial));
    if machine.state == MachineState::Retired {
        return Ok(None);
    }
    if is(&machine.cert_serial) {
        return Ok(Some(machine));
    }
    let Some(next) = machine
        .cert_serial_next
        .clone()
        .filter(|_| is(&machine.cert_serial_next))
    else {
        let previous = previous_too
            && registry
                .previous_certificate_in_grace(&machine.id, serial)
                .await?;
        return Ok(previous.then_some(machine));
    };
    if let MachineChange::Done(machine) = registry
        .promote_next_certificate(&machine.id, &next)
        .await?
    {
        return Ok(Some(*machine));
    }
    Ok(registry
        .find_live(machine_name)
        .await?
        .filter(|m| m.id == machine.id && m.state != MachineState::Retired)
        .filter(|m| is(&m.cert_serial)))
}
