//! An expired certificate recovered on the public entry point (core
//! decision 0099).

use base64::Engine as _;
use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_ASN1};
use x509_parser::prelude::{FromDer, X509Certificate};

use super::*;
use crate::ports::{RecordedRenewals, Renewal};

/// A machine whose day's certificate ended while it was off: the agent
/// started again.
async fn expired(w: &World) -> (TestAgent, Credentials) {
    let mut agent = w.agent(Mode::Rolling);
    assert_eq!(agent.step().await.unwrap(), Step::Join);
    let old = w.current();
    w.clock.advance(H * 25);
    (w.agent(Mode::Rolling), old)
}

/// Whether `proof` is `old`'s key's signature over the recovery's message.
fn proves(old: &Credentials, r: &crate::api::Recovery, name: &str) -> bool {
    let (_, pem) = x509_parser::pem::parse_x509_pem(old.cert_pem.as_bytes()).unwrap();
    let (_, cert) = X509Certificate::from_der(&pem.contents).unwrap();
    let key = cert.public_key().subject_public_key.data.as_ref();
    let signature = base64::engine::general_purpose::STANDARD.decode(&r.proof);
    let message = crate::recover::message(&r.nonce, &r.csr, name);
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, key)
        .verify(&message, &signature.unwrap())
        .is_ok()
}

#[tokio::test]
async fn at_start_an_expired_certificate_is_recovered_and_taken() {
    let w = World::new(H * 24);
    let (mut agent, old) = expired(&w).await;
    assert_eq!(agent.step().await.unwrap(), Step::Recover);
    let recoveries = w.api.recoveries();
    assert_eq!(recoveries.len(), 1);
    let r = &recoveries[0];
    assert_eq!(r.certificate, old.cert_pem, "the old one sent");
    let name = crate::recover::common_name(&old.cert_pem).unwrap();
    assert!(proves(&old, r, &name), "signed with the old key");
    let now = w.current();
    assert_ne!(now.key_pem, old.key_pem, "a new key, in place");
    assert!(w.store().next().unwrap().is_none());
    assert_eq!(
        w.ran(),
        ["reload", "reload"],
        "the join's and the recovery's"
    );
    // And it renews as before from then on.
    until(&mut agent, Step::Renew).await;
}

#[tokio::test]
async fn a_refused_recovery_tries_again_with_backoff_and_never_stops() {
    let w = World::new(H * 24);
    let (agent, _) = expired(&w).await;
    let recorded = RecordedRenewals::default();
    let mut agent = agent.with_renewals(Arc::new(recorded.clone()));
    w.api.plan([
        Plan::Fail(CallError::Refused),
        Plan::Fail(CallError::Network("down".into())),
        Plan::Fail(CallError::Refused),
    ]);
    let mut waits = Vec::new();
    for _ in 0..3 {
        assert_eq!(agent.step().await.unwrap(), Step::Recover);
        match agent.step().await.unwrap() {
            Step::Wait(wait) => waits.push(wait),
            other => panic!("{other:?}"),
        }
    }
    let s = Duration::from_secs;
    assert_eq!(waits, [s(5), s(10), s(20)]);
    assert_eq!(agent.step().await.unwrap(), Step::Recover);
    use Renewal::{Recovered, RecoveryFailed, RecoveryRefused};
    assert_eq!(
        recorded.all(),
        [RecoveryRefused, RecoveryFailed, RecoveryRefused, Recovered]
    );
    assert!(
        !w.store().refused(),
        "nothing remembered: a person may mend it"
    );
}

#[tokio::test]
async fn a_certificate_that_ends_while_the_agent_runs_is_recovered() {
    // An hour's certificate ends before its renewal, every 8 hours, is due.
    let w = World::new(H);
    let mut agent = w.agent(Mode::Rolling);
    assert_eq!(agent.step().await.unwrap(), Step::Join);
    let step = loop {
        match agent.step().await.unwrap() {
            Step::Recover => break Step::Recover,
            Step::Renew | Step::Wait(_) => continue,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(step, Step::Recover);
}

#[tokio::test]
async fn without_a_public_url_an_ended_certificate_stops_the_agent() {
    let w = World::new(H * 24);
    let (_, _) = expired(&w).await;
    let mut settings = w.settings(Mode::Rolling);
    settings.public_url = None;
    let store = FileStore::open(w.dir()).unwrap();
    let mut agent = Agent::new(
        settings,
        store,
        w.api.clone(),
        w.clock.clone(),
        w.commands.clone(),
    );
    agent.start().unwrap();
    assert!(matches!(agent.step().await, Err(Fatal::Ended)));
}
