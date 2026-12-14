//! A machine role's client (0066, point 6): a token for the certificate of
//! an approved or draining machine of the role, 15 minutes, naming it; every
//! other case `invalid_client`.

use super::*;
use crate::domain::{
    Machine, MachineCertificate, MachineChange, MachineId, MachineRegistry, MachineRole,
    MachineState, NewJoinToken, RedeemRefusal,
};

/// The machines by name; promotes a next serial as PostgreSQL does. A
/// machine in `stale` is read once as it was there, before another request
/// promoted its next serial.
/// The third: the serial before the last promotion, while its grace lasts.
#[derive(Default)]
struct Machines(
    Mutex<HashMap<String, Machine>>,
    Mutex<Option<Machine>>,
    Arc<Mutex<Option<String>>>,
);

#[async_trait::async_trait]
impl MachineRegistry for Machines {
    async fn issue_token(&self, _: &NewJoinToken) -> Result<String, RepositoryError> {
        unreachable!()
    }
    async fn redeem(
        &self,
        _: &str,
        _: &str,
        _: SystemTime,
    ) -> Result<Result<Machine, RedeemRefusal>, RepositoryError> {
        unreachable!()
    }
    async fn create_approved(
        &self,
        _: &str,
        _: MachineRole,
        _: SystemTime,
    ) -> Result<Option<Machine>, RepositoryError> {
        unreachable!()
    }
    async fn transition(
        &self,
        _: &MachineId,
        _: MachineState,
        _: &AdminId,
        _: SystemTime,
    ) -> Result<MachineChange, RepositoryError> {
        unreachable!()
    }
    async fn record_certificate(
        &self,
        _: &MachineId,
        _: &str,
        _: SystemTime,
    ) -> Result<MachineChange, RepositoryError> {
        unreachable!()
    }
    async fn record_next_certificate(
        &self,
        _: &MachineId,
        _: &str,
        _: SystemTime,
    ) -> Result<MachineChange, RepositoryError> {
        unreachable!()
    }
    async fn promote_next_certificate(
        &self,
        id: &MachineId,
        serial: &str,
    ) -> Result<MachineChange, RepositoryError> {
        let mut all = self.0.lock().unwrap();
        let Some(m) = all.values_mut().find(|m| &m.id == id) else {
            return Ok(MachineChange::NotFound);
        };
        if m.cert_serial_next.as_deref() != Some(serial) {
            return Ok(MachineChange::NotAllowed(m.state));
        }
        *self.2.lock().unwrap() = m.cert_serial.take();
        m.cert_serial = m.cert_serial_next.take();
        Ok(MachineChange::Done(Box::new(m.clone())))
    }
    async fn previous_certificate_in_grace(
        &self,
        _: &MachineId,
        serial: &str,
    ) -> Result<bool, RepositoryError> {
        let previous = self.2.lock().unwrap();
        Ok(previous
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case(serial)))
    }
    async fn find(&self, _: &MachineId) -> Result<Option<Machine>, RepositoryError> {
        unreachable!()
    }
    async fn find_live(&self, name: &str) -> Result<Option<Machine>, RepositoryError> {
        let mut stale = self.1.lock().unwrap();
        if stale.as_ref().is_some_and(|m| m.name == name) {
            return Ok(stale.take());
        }
        Ok(self.0.lock().unwrap().get(name).cloned())
    }
    async fn list(&self) -> Result<Vec<Machine>, RepositoryError> {
        unreachable!()
    }
}

fn machine(name: &str, role: MachineRole, state: MachineState) -> Machine {
    Machine {
        id: MachineId::new(format!("id-{name}")),
        name: name.into(),
        role,
        pool: None,
        state,
        version: None,
        cert_serial: Some("aa01".into()),
        cert_not_after: None,
        cert_serial_next: Some("bb02".into()),
        cert_not_after_next: None,
        created_at: SystemTime::UNIX_EPOCH,
        approved_at: None,
        approved_by: None,
        retired_at: None,
        retired_by: None,
        address: None,
        drives: None,
    }
}

fn cert(unit: &str, name: &str, serial: &str) -> MachineCertificate {
    MachineCertificate {
        organization: Some("qd".into()),
        unit: Some(unit.into()),
        common_name: Some(name.into()),
        serial: serial.into(),
        not_before: SystemTime::UNIX_EPOCH,
        not_after: SystemTime::UNIX_EPOCH,
    }
}

/// `gestion` as the workers' client, and one machine of each state.
fn workers() -> Fixture {
    workers_with_previous().0
}

/// [`workers`], and the registry's serial before its last promotion.
fn workers_with_previous() -> (Fixture, Arc<Mutex<Option<String>>>) {
    use MachineState::*;
    let settings = ClientSettings {
        client_credentials: true,
        audiences: vec!["quality-worker".into()],
        ..ClientSettings::default()
    };
    let role = MachineRole::TrinoWorker;
    let mut f = fixture_with(ClientAuth::Certificate { role }, settings);
    let machines = Machines::default();
    for (name, role, state) in [
        ("w-approved", role, Approved),
        ("w-draining", role, Draining),
        ("w-pending", role, Pending),
        ("w-retired", role, Retired),
        ("t-coordinator", MachineRole::TrinoCoordinator, Approved),
    ] {
        let m = machine(name, role, state);
        machines.0.lock().unwrap().insert(name.into(), m);
    }
    let previous = machines.2.clone();
    f.server = f.server.with_machines(Arc::new(machines));
    (f, previous)
}

fn asking(certificate: Option<MachineCertificate>) -> TokenRequest {
    TokenRequest {
        grant_type: Some("client_credentials".into()),
        client_id: Some("gestion".into()),
        audience: Some("quality-worker".into()),
        client_certificate: certificate,
        ..TokenRequest::default()
    }
}

#[tokio::test]
async fn an_approved_or_draining_machine_gets_15_minutes_that_name_it() {
    let f = workers();
    for name in ["w-approved", "w-draining"] {
        let req = asking(Some(cert("trino-worker", name, "AA01")));
        let token = f.server.token(&req).await.unwrap();
        assert_eq!(token.expires_in, 900);
        let c = claims(&token.access_token);
        assert_eq!(c["exp"].as_u64().unwrap() - c["iat"].as_u64().unwrap(), 900);
        assert_eq!(
            (c["machine"].as_str(), c["sub"].as_str()),
            (Some(name), Some("gestion"))
        );
        let client = f
            .server
            .machine_client(&token.access_token, "quality-worker");
        assert_eq!(client.as_deref(), Some("gestion"));
        // The worker routes read the machine too (0066, step 7).
        let caller = f
            .server
            .machine_caller(&token.access_token, "quality-worker");
        assert_eq!(caller, Some(("gestion".into(), Some(name.into()))));
    }
}

#[tokio::test]
async fn a_machine_role_refuses_everything_else_as_invalid_client() {
    let f = workers();
    let mut other_o = cert("trino-worker", "w-approved", "aa01");
    other_o.organization = Some("evil".into());
    let refused = [
        asking(None),
        asking(Some(cert("trino-worker", "w-pending", "aa01"))),
        asking(Some(cert("trino-worker", "w-retired", "aa01"))),
        asking(Some(cert("trino-worker", "w-unknown", "aa01"))),
        asking(Some(cert("trino-worker", "w-approved", "cc03"))),
        asking(Some(cert("trino-coordinator", "t-coordinator", "aa01"))),
        // A worker's OU on another role's machine.
        asking(Some(cert("trino-worker", "t-coordinator", "aa01"))),
        asking(Some(other_o)),
        TokenRequest {
            client_secret: Some("s".into()),
            ..asking(Some(cert("trino-worker", "w-approved", "aa01")))
        },
    ];
    for req in &refused {
        assert_eq!(
            f.server.token(req).await,
            Err(TokenError::InvalidClient),
            "{req:?}"
        );
    }
    // Never by a code either.
    let code = TokenRequest {
        client_certificate: Some(cert("trino-worker", "w-approved", "aa01")),
        ..token_request("code-1")
    };
    assert_eq!(f.server.token(&code).await, Err(TokenError::InvalidClient));
}

#[tokio::test]
async fn the_next_certificate_is_taken_and_the_one_before_refused_after_its_grace() {
    let (f, previous) = workers_with_previous();
    let next = asking(Some(cert("trino-worker", "w-approved", "bb02")));
    assert!(f.server.token(&next).await.is_ok());
    assert!(f.server.token(&next).await.is_ok());
    // Within its grace the one before still passes.
    let old = asking(Some(cert("trino-worker", "w-approved", "AA01")));
    assert!(f.server.token(&old).await.is_ok());
    // Its grace over, refused.
    *previous.lock().unwrap() = None;
    assert_eq!(f.server.token(&old).await, Err(TokenError::InvalidClient));
    // Another machine's serial never passes as a previous one.
    let other = asking(Some(cert("trino-worker", "w-draining", "aa01")));
    assert!(f.server.token(&other).await.is_ok());
    let wrong = asking(Some(cert("trino-worker", "w-approved", "cc03")));
    assert_eq!(f.server.token(&wrong).await, Err(TokenError::InvalidClient));
}

#[tokio::test]
async fn a_next_certificate_another_request_just_promoted_is_accepted() {
    use crate::app::machines::accept_certificate;
    let machines = Machines::default();
    let before = machine(
        "w-approved",
        MachineRole::TrinoWorker,
        MachineState::Approved,
    );
    let mut after = before.clone();
    after.cert_serial = after.cert_serial_next.take();
    machines
        .0
        .lock()
        .unwrap()
        .insert("w-approved".into(), after);
    *machines.1.lock().unwrap() = Some(before);
    let accepted = accept_certificate(
        &machines,
        &cert("trino-worker", "w-approved", "BB02"),
        SystemTime::now(),
    )
    .await
    .unwrap();
    assert_eq!(
        accepted.and_then(|a| a.machine.cert_serial).as_deref(),
        Some("bb02")
    );
    // The one before stays refused.
    let old = accept_certificate(
        &machines,
        &cert("trino-worker", "w-approved", "aa01"),
        SystemTime::now(),
    )
    .await
    .unwrap();
    assert!(old.is_none());
}

#[tokio::test]
async fn without_the_machines_no_certificate_authenticates() {
    let settings = ClientSettings {
        client_credentials: true,
        audiences: vec!["quality-worker".into()],
        ..ClientSettings::default()
    };
    let role = MachineRole::TrinoWorker;
    let f = fixture_with(ClientAuth::Certificate { role }, settings);
    let req = asking(Some(cert("trino-worker", "w-approved", "aa01")));
    assert_eq!(f.server.token(&req).await, Err(TokenError::InvalidClient));
}

#[tokio::test]
async fn a_secret_client_keeps_its_day_whatever_certificate_comes() {
    let settings = ClientSettings {
        client_credentials: true,
        audiences: vec!["quality-worker".into()],
        ..ClientSettings::default()
    };
    let secret = ClientAuth::Secret { hash: "h:s".into() };
    let f = fixture_with(secret, settings);
    let req = TokenRequest {
        client_secret: Some("s".into()),
        ..asking(Some(cert("trino-worker", "w-approved", "aa01")))
    };
    let token = f.server.token(&req).await.unwrap();
    assert_eq!(token.expires_in, TOKEN_TTL.as_secs());
    assert!(claims(&token.access_token).get("machine").is_none());
}

#[test]
fn discovery_lists_tls_client_auth() {
    let methods = workers().server.discovery()["token_endpoint_auth_methods_supported"].clone();
    assert!(methods
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m == "tls_client_auth"));
}
