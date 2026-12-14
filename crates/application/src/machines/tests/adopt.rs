//! A certificate newer than the one a machine is recorded with is taken
//! back as its own (user's ruling of 2026-12-14): a restore of a database
//! copied before the machine's last renewal. Over memory; the SQL's compare
//! and set and real certificates are in `api`'s
//! `tests/machines_adopt_it.rs`.

use auth_gateway::{MachineCertificate, RevokedBefore, RevokedCertificate};

use super::*;

const HOUR: Duration = Duration::from_secs(3600);
const SKEW: Duration = Duration::from_secs(300);

/// The moment the recorded certificate was signed.
fn signed_at() -> SystemTime {
    SystemTime::UNIX_EPOCH + DAY * 10
}

struct Adopt {
    w: World,
    registry: Arc<Memory>,
    machine: Machine,
}

/// worker-01, approved, recorded with `aa01` signed at [`signed_at`] (a
/// day's term), the clock 9 hours later.
async fn restored() -> Adopt {
    let registry = Arc::new(Memory::default());
    let audit = Arc::new(Audit::default());
    let clock = Arc::new(FixedClock(Mutex::new(signed_at())));
    let service = MachinesService::new(
        registry.clone(),
        Arc::new(Mint::default()),
        audit.clone(),
        clock.clone(),
    )
    .with_signer(Arc::new(Signer::default()));
    let w = World {
        service,
        audit,
        clock,
    };
    let m = w.joined("worker-01").await;
    w.service.approve(&m.id, &admin(), &origin()).await.unwrap();
    registry
        .record_certificate(&m.id, "aa01", signed_at() + DAY)
        .await
        .unwrap();
    w.advance(HOUR * 9);
    let machine = registry.find(&m.id).await.unwrap().unwrap();
    Adopt {
        w,
        registry,
        machine,
    }
}

/// A worker's certificate for `name`, signed at `signed`, a day long.
fn cert(name: &str, serial: &str, signed: SystemTime) -> MachineCertificate {
    MachineCertificate {
        organization: Some("qd".into()),
        unit: Some("trino-worker".into()),
        common_name: Some(name.into()),
        serial: serial.into(),
        not_before: signed - SKEW,
        not_after: signed + DAY,
    }
}

impl Adopt {
    async fn serial(&self) -> Option<String> {
        let m = self.registry.find(&self.machine.id).await.unwrap().unwrap();
        m.cert_serial
    }

    fn adoptions(&self) -> Vec<String> {
        let events = self.w.audit.0.lock().unwrap();
        events
            .iter()
            .filter(|e| e.event_type == AuditEventType::CertificateAdopted)
            .map(|e| format!("{} {} {:?}", e.action, e.resource, e.service_account))
            .collect()
    }
}

#[tokio::test]
async fn a_newer_certificate_after_a_restore_is_taken_back_and_audited() {
    let a = restored().await;
    let renewed = cert("worker-01", "BB02", signed_at() + HOUR * 8);
    let Ok(Acceptance::Accepted(m)) = a.w.service.accepts(&renewed).await else {
        panic!("the renewed certificate is taken back");
    };
    assert_eq!(m.cert_serial.as_deref(), Some("bb02"));
    assert_eq!(m.cert_not_after, Some(renewed.not_after));
    assert_eq!(
        a.adoptions(),
        ["adopt:aa01:bb02 machine/worker-01 Some(\"worker-01\")"]
    );
    // Now the one in use: no second adoption; the recorded one is refused.
    assert!(matches!(
        a.w.service.accepts(&renewed).await,
        Ok(Acceptance::Accepted(_))
    ));
    let old = cert("worker-01", "aa01", signed_at());
    assert_eq!(a.w.service.accepts(&old).await, Ok(Acceptance::Refused));
    assert_eq!(a.adoptions().len(), 1);
    // A machine's call is accepted through it (the registry's token).
    let call = a.w.service.registry_caller(&renewed, &origin()).await;
    assert!(matches!(call, Ok(RegistryCaller::Approved(_))));
}

#[tokio::test]
async fn renewing_from_a_newer_certificate_takes_it_back_first() {
    let a = restored().await;
    let renewed = cert("worker-01", "bb02", signed_at() + HOUR * 8);
    let accepted = a.w.service.accepts_current(&renewed).await;
    assert!(matches!(accepted, Ok(Acceptance::Accepted(_))));
    assert_eq!(a.serial().await.as_deref(), Some("bb02"));
}

#[tokio::test]
async fn an_older_or_as_old_certificate_is_refused() {
    let a = restored().await;
    for (serial, signed) in [
        ("bb01", signed_at() - HOUR * 8),
        ("bb02", signed_at()),
        // Signed within the CA's five minutes of skew: not later.
        ("bb03", signed_at() + SKEW),
    ] {
        let older = cert("worker-01", serial, signed);
        assert_eq!(
            a.w.service.accepts(&older).await,
            Ok(Acceptance::Refused),
            "{serial}"
        );
    }
    assert_eq!(a.serial().await.as_deref(), Some("aa01"));
    assert!(a.adoptions().is_empty());
}

#[tokio::test]
async fn a_revoked_serial_or_one_before_the_revocation_moment_is_refused() {
    let a = restored().await;
    let now = a.w.clock.now();
    let listed = cert("worker-01", "cc03", signed_at() + HOUR * 8);
    a.registry
        .revoke_certificates(
            &[RevokedCertificate {
                serial: "cc03".into(),
                machine_name: "worker-01".into(),
                role: TrinoWorker,
                not_after: Some(listed.not_after),
                reason: "restored".into(),
            }],
            now,
        )
        .await
        .unwrap();
    assert_eq!(a.w.service.accepts(&listed).await, Ok(Acceptance::Refused));

    let before = signed_at() + HOUR * 8;
    a.registry
        .revoke_before(
            &RevokedBefore {
                machine_name: "worker-01".into(),
                role: TrinoWorker,
                before,
                reason: "replaced".into(),
            },
            now,
        )
        .await
        .unwrap();
    let earlier = cert("worker-01", "dd04", before - HOUR);
    assert_eq!(a.w.service.accepts(&earlier).await, Ok(Acceptance::Refused));
    // Another machine's moment does not touch it; one starting at the
    // moment passes, as at the gates.
    let at = MachineCertificate {
        not_before: before,
        ..cert("worker-01", "ee05", before)
    };
    assert!(matches!(
        a.w.service.accepts(&at).await,
        Ok(Acceptance::Accepted(_))
    ));
    assert_eq!(a.serial().await.as_deref(), Some("ee05"));
}

#[tokio::test]
async fn another_machine_s_role_name_or_an_expired_certificate_is_refused() {
    let a = restored().await;
    let signed = signed_at() + HOUR * 8;
    let other_role = MachineCertificate {
        unit: Some("lake".into()),
        ..cert("worker-01", "bb02", signed)
    };
    let other_org = MachineCertificate {
        organization: Some("other".into()),
        ..cert("worker-01", "bb03", signed)
    };
    let unknown = cert("worker-09", "bb04", signed);
    let expired = MachineCertificate {
        not_after: a.w.clock.now(),
        ..cert("worker-01", "bb05", signed)
    };
    let not_hex = cert("worker-01", "zz06", signed);
    for presented in [other_role, other_org, unknown, expired, not_hex] {
        assert_eq!(
            a.w.service.accepts(&presented).await,
            Ok(Acceptance::Refused),
            "{}",
            presented.serial
        );
    }
    assert_eq!(a.serial().await.as_deref(), Some("aa01"));
    // A retired machine takes nothing back.
    a.w.service
        .retire(&a.machine.id, &admin(), &origin())
        .await
        .unwrap();
    let renewed = cert("worker-01", "bb07", signed);
    assert_eq!(a.w.service.accepts(&renewed).await, Ok(Acceptance::Refused));
    assert!(a.adoptions().is_empty());
}

#[tokio::test]
async fn presented_at_once_it_is_taken_back_once() {
    let a = restored().await;
    let renewed = cert("worker-01", "bb02", signed_at() + HOUR * 8);
    let s = &a.w.service;
    let (one, two, three) = tokio::join!(
        s.accepts(&renewed),
        s.accepts(&renewed),
        s.accepts(&renewed)
    );
    for r in [one, two, three] {
        assert!(matches!(r, Ok(Acceptance::Accepted(_))));
    }
    assert_eq!(a.adoptions().len(), 1);
    // Two newer ones: the newest stays, the other is then older.
    a.w.advance(HOUR * 8);
    let newest = cert("worker-01", "cc03", signed_at() + HOUR * 16);
    let between = cert("worker-01", "bb09", signed_at() + HOUR * 12);
    assert!(matches!(
        s.accepts(&newest).await,
        Ok(Acceptance::Accepted(_))
    ));
    assert_eq!(s.accepts(&between).await, Ok(Acceptance::Refused));
    assert_eq!(a.serial().await.as_deref(), Some("cc03"));
}
