//! An expired machine recovers its certificate (decision 0099), over memory
//! and the fake CA: the nonce, the dates, the proof and the state. The real
//! CA's checks (another CA, a replaced serial, a retired machine) are in
//! `api`'s `tests/machines_recover_it.rs`.

use base64::Engine as _;

use super::*;

const CERT: &str = "cert trino-worker worker-01";

/// worker-01 joined (its certificate `CERT`, ending a day after the
/// epoch) and approved.
async fn approved(w: &World) -> Machine {
    let issued = w.issue().await;
    let s = &w.service;
    let o = origin();
    let m = s
        .join(&issued.token, "worker-01", "csr", &o)
        .await
        .unwrap()
        .machine;
    s.approve(&m.id, &admin(), &origin()).await.unwrap()
}

/// A request for `nonce`, its proof made over `name`.
fn request(nonce: &str, name: &str) -> RecoverRequest {
    let message = recovery_message(nonce, "csr", name);
    RecoverRequest {
        certificate: CERT.into(),
        csr: "csr".into(),
        nonce: nonce.into(),
        proof: base64::engine::general_purpose::STANDARD.encode(message),
    }
}

async fn recover(w: &World, request: &RecoverRequest) -> Result<Renewed, RecoverError> {
    w.service.recover(request, &origin()).await
}

fn actions(w: &World) -> Vec<String> {
    let events = w.audit.0.lock().unwrap();
    let all = events.iter().map(|e| e.action.clone());
    all.filter(|a| a.starts_with("recover:")).collect()
}

#[tokio::test]
async fn an_expired_machine_recovers_once_per_nonce() {
    let w = world();
    let m = approved(&w).await;
    w.advance(DAY * 2);
    let nonce = w.service.recover_nonce().unwrap();
    let recovered = recover(&w, &request(&nonce, "worker-01")).await.unwrap();
    assert_eq!(recovered.certificate, CERT);
    assert_eq!(recovered.machine.id, m.id);
    assert_eq!(recovered.machine.cert_serial_next.as_deref(), Some("ab12"));
    // The nonce was used.
    let again = recover(&w, &request(&nonce, "worker-01")).await;
    assert_eq!(again.unwrap_err(), RecoverError::Refused);
    assert_eq!(actions(&w), ["recover:trino-worker", "recover:nonce"]);
}

#[tokio::test]
async fn a_nonce_lasts_a_minute_and_must_be_given() {
    let w = world();
    approved(&w).await;
    w.advance(DAY * 2);
    let nonce = w.service.recover_nonce().unwrap();
    w.advance(RECOVER_NONCE_TTL);
    let late = recover(&w, &request(&nonce, "worker-01")).await;
    let invented = recover(&w, &request("invented", "worker-01")).await;
    assert_eq!(late.unwrap_err(), RecoverError::Refused);
    assert_eq!(invented.unwrap_err(), RecoverError::Refused);
    assert_eq!(actions(&w), ["recover:nonce", "recover:nonce"]);
}

#[tokio::test]
async fn only_an_expired_certificate_within_the_grace_recovers() {
    let w = world();
    approved(&w).await;
    let s = &w.service;
    // Not expired yet: the renew route is for it.
    let nonce = s.recover_nonce().unwrap();
    let early = recover(&w, &request(&nonce, "worker-01")).await;
    assert_eq!(early.unwrap_err(), RecoverError::Refused);
    // At the grace's end, no more.
    w.advance(DAY + DEFAULT_RECOVER_GRACE);
    let nonce = s.recover_nonce().unwrap();
    let late = recover(&w, &request(&nonce, "worker-01")).await;
    assert_eq!(late.unwrap_err(), RecoverError::Refused);
    // A shorter grace set.
    let short = s.clone().with_recover_grace(Duration::from_secs(3600));
    let nonce = short.recover_nonce().unwrap();
    let r = short
        .recover(&request(&nonce, "worker-01"), &origin())
        .await;
    assert_eq!(r.unwrap_err(), RecoverError::Refused);
    assert_eq!(
        actions(&w),
        ["recover:not-expired", "recover:grace", "recover:grace"]
    );
}

#[tokio::test]
async fn the_grace_is_at_most_ninety_days() {
    let w = world();
    approved(&w).await;
    let s = w.service.clone().with_recover_grace(MAX_RECOVER_GRACE * 2);
    w.advance(DAY + MAX_RECOVER_GRACE);
    let nonce = s.recover_nonce().unwrap();
    let r = s.recover(&request(&nonce, "worker-01"), &origin()).await;
    assert_eq!(r.unwrap_err(), RecoverError::Refused);
    assert_eq!(actions(&w), ["recover:grace"]);
}

#[tokio::test]
async fn a_bad_proof_a_pending_machine_and_a_foreign_certificate_are_refused() {
    let w = world();
    let issued = w.issue().await;
    let s = &w.service;
    s.join(&issued.token, "worker-01", "csr", &origin())
        .await
        .unwrap();
    w.advance(DAY * 2);
    // A proof over another name.
    let nonce = s.recover_nonce().unwrap();
    let other = recover(&w, &request(&nonce, "worker-02")).await;
    assert_eq!(other.unwrap_err(), RecoverError::Refused);
    // Pending: never.
    let nonce = s.recover_nonce().unwrap();
    let pending = recover(&w, &request(&nonce, "worker-01")).await;
    assert_eq!(pending.unwrap_err(), RecoverError::Refused);
    // Not a certificate of the CA.
    let nonce = s.recover_nonce().unwrap();
    let mut forged = request(&nonce, "worker-01");
    forged.certificate = "forged".into();
    assert_eq!(
        recover(&w, &forged).await.unwrap_err(),
        RecoverError::Refused
    );
    assert_eq!(
        actions(&w),
        ["recover:proof", "recover:state", "recover:certificate"]
    );
    // Nothing of the proof or the certificate is in the audit.
    let events = w.audit.0.lock().unwrap();
    assert!(events.iter().all(|e| !e.action.contains("csr")));
}

#[tokio::test]
async fn without_a_ca_nothing_recovers() {
    let w = world();
    let s = MachinesService::new(
        Arc::new(Memory::default()),
        Arc::new(Mint::default()),
        w.audit.clone(),
        w.clock.clone(),
    );
    assert_eq!(s.recover_nonce(), Err(RecoverError::Unavailable));
    let r = s.recover(&request("n", "worker-01"), &origin()).await;
    assert_eq!(r.unwrap_err(), RecoverError::Unavailable);
}
