use std::time::{Duration, SystemTime, UNIX_EPOCH};

use prometheus_client::registry::Registry;

use super::NodeMetrics;
use crate::cert::tests::TestCa;
use crate::ports::{Renewal, Renewals};
use crate::store::FileStore;
use crate::testing::TempDir;

fn samples(registry: &Registry) -> Vec<logging::metrics::Sample> {
    let mut text = String::new();
    prometheus_client::encoding::text::encode(&mut text, registry).unwrap();
    logging::metrics::samples(&text).unwrap()
}

#[test]
fn every_label_is_a_result_of_the_fixed_list() {
    let mut registry = Registry::default();
    let metrics = NodeMetrics::register(&mut registry);
    metrics.renewed(Renewal::Ok);
    metrics.renewed(Renewal::Failed);
    metrics.renewed(Renewal::Failed);
    let results: Vec<_> = Renewal::ALL.iter().map(|r| r.as_str()).collect();
    let all = samples(&registry);
    for s in &all {
        match s.name.as_str() {
            "qd_node_renewals_total" => {
                assert_eq!(s.labels.len(), 1, "{s:?}");
                assert!(results.contains(&s.label("result").unwrap()), "{s:?}");
            }
            "qd_node_certificate_expiry_timestamp_seconds" | "qd_node_certificate_seconds_left" => {
                assert!(s.labels.is_empty());
            }
            other => panic!("unexpected metric {other}"),
        }
    }
    let count = |result: &str| {
        all.iter()
            .find(|s| s.label("result") == Some(result))
            .map(|s| s.value)
    };
    assert_eq!(
        (count("ok"), count("failed"), count("refused")),
        (Some(1.0), Some(2.0), Some(0.0))
    );
}

#[test]
fn the_expiry_is_the_certificate_in_use() {
    let tmp = TempDir::new();
    let store = FileStore::open(tmp.path()).unwrap();
    let mut registry = Registry::default();
    let metrics = NodeMetrics::register(&mut registry);
    // No certificate yet: nothing read, 0 stays.
    metrics.read_expiry(&store);
    let expiry = |registry: &Registry| {
        samples(registry)
            .into_iter()
            .find(|s| s.name == "qd_node_certificate_expiry_timestamp_seconds")
            .unwrap()
            .value
    };
    assert!(expiry(&registry).abs() < f64::EPSILON);
    let from = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let lifetime = Duration::from_secs(24 * 3600);
    store
        .store_next(&TestCa::new().credentials(from, lifetime))
        .unwrap();
    assert!(store.promote().unwrap());
    metrics.read_expiry(&store);
    let ends = (from + lifetime)
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap();
    assert!((expiry(&registry) - ends.as_secs_f64()).abs() < 1.0);
}

#[test]
fn the_time_left_is_nan_until_read_and_negative_once_expired() {
    let tmp = TempDir::new();
    let store = FileStore::open(tmp.path()).unwrap();
    let mut registry = Registry::default();
    let metrics = NodeMetrics::register(&mut registry);
    let left = |registry: &Registry| {
        samples(registry)
            .into_iter()
            .find(|s| s.name == "qd_node_certificate_seconds_left")
            .unwrap()
            .value
    };
    metrics.read_expiry(&store);
    assert!(left(&registry).is_nan(), "no certificate: no alert");
    let from = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let lifetime = Duration::from_secs(24 * 3600);
    store
        .store_next(&TestCa::new().credentials(from, lifetime))
        .unwrap();
    assert!(store.promote().unwrap());
    metrics.read_expiry_at(&store, from + Duration::from_secs(20 * 3600));
    assert!((left(&registry) - 4.0 * 3600.0).abs() < 1.0);
    metrics.read_expiry_at(&store, from + Duration::from_secs(25 * 3600));
    assert!((left(&registry) + 3600.0).abs() < 1.0);
}

#[tokio::test]
async fn its_port_presents_the_machine_certificate_and_asks_one_of_its_ca() {
    let tmp = TempDir::new();
    let store = FileStore::open(tmp.path()).unwrap();
    let ca = TestCa::new();
    store.write_ca(&ca.cert_pem).unwrap();
    let day = Duration::from_secs(24 * 3600);
    let from = SystemTime::now() - Duration::from_secs(60);
    store.store_next(&ca.credentials(from, day)).unwrap();
    assert!(store.promote().unwrap());
    let (_, file) = NodeMetrics::file(store.clone(), tmp.path().join("unused"));
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = logging::metrics::port::serve(
        tcp,
        Some(store.dir().to_path_buf()),
        std::sync::Arc::new(file),
    )
    .unwrap();
    let url = format!("https://node-01:{}/metrics", addr.port());
    let client = |identity: Option<String>| {
        let mut builder = reqwest::Client::builder()
            .no_proxy()
            .resolve("node-01", addr)
            .add_root_certificate(reqwest::Certificate::from_pem(ca.cert_pem.as_bytes()).unwrap());
        if let Some(pem) = identity {
            builder = builder.identity(reqwest::Identity::from_pem(pem.as_bytes()).unwrap());
        }
        builder.build().unwrap()
    };

    let alloy = client(Some(ca.credentials(from, day).bundle()));
    let text = alloy.get(&url).send().await.unwrap().text().await.unwrap();
    let left = logging::metrics::samples(&text)
        .unwrap()
        .into_iter()
        .find(|s| s.name == "qd_node_certificate_seconds_left")
        .unwrap();
    assert!(
        left.value > 0.0 && left.value <= day.as_secs_f64(),
        "{left:?}"
    );
    assert!(
        client(None).get(&url).send().await.is_err(),
        "no client certificate"
    );
}
