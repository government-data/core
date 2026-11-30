//! Where a machine joined or renewed from (ruling 106).

use super::*;

fn from(ip: &str) -> Origin {
    Origin {
        ip: ip.into(),
        user_agent: None,
    }
}

async fn address_of(w: &World, name: &str) -> Option<String> {
    let all = w.service.list().await.unwrap();
    all.into_iter().find(|m| m.name == name).unwrap().address
}

#[tokio::test]
async fn a_machine_keeps_the_address_it_last_joined_or_renewed_from() {
    let w = world();
    let issued = w.issue().await;
    let s = &w.service;
    let first = from("10.0.1.7");
    let joined = s.join(&issued.token, "worker-01", "csr", &first);
    let m = joined.await.unwrap().machine;
    assert_eq!(
        address_of(&w, "worker-01").await.as_deref(),
        Some("10.0.1.7")
    );

    let end = SystemTime::UNIX_EPOCH + DAY;
    s.record_certificate(&m.id, "0a", end, &origin())
        .await
        .unwrap();
    let old = presented("trino-worker", "worker-01", "0a");
    s.renew(&old, "csr", &from("10.0.1.8")).await.unwrap();
    assert_eq!(
        address_of(&w, "worker-01").await.as_deref(),
        Some("10.0.1.8")
    );

    // Not a loopback, unspecified or unreadable one.
    for ip in ["127.0.0.1", "::1", "0.0.0.0", "unknown"] {
        s.renew(&old, "csr", &from(ip)).await.unwrap();
        assert_eq!(
            address_of(&w, "worker-01").await.as_deref(),
            Some("10.0.1.8"),
            "{ip}"
        );
    }
}
