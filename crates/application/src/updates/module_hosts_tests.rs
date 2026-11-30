use serde_json::json;

use super::*;

fn module(name: &str, extra: serde_json::Value) -> InstalledModule {
    let mut m = json!({ "name": name, "version": "0.1.0" });
    for (k, v) in extra.as_object().unwrap() {
        m[k] = v.clone();
    }
    serde_json::from_value(m).unwrap()
}

fn observability() -> InstalledModule {
    module(
        "observability",
        json!({
            "internal_hosts": [
                { "prefix": "mimir", "service": "gate", "port": 8443 },
                { "prefix": "loki", "service": "gate", "port": 8444 }],
            "capabilities": [{ "name": "metrics", "version": 1,
                "properties": { "host-prefix": "mimir", "query-path": "/prometheus" } }]
        }),
    )
}

#[test]
fn the_cas_prefixes_are_taken_once_each() {
    assert_eq!(check(&[observability()]), Ok(()));
    let trino = module(
        "engine-trino",
        json!({ "internal_hosts": [{ "prefix": "trino", "service": "proxy", "port": 8443 }] }),
    );
    assert_eq!(check(&[observability(), trino]), Ok(()));
    let again = module(
        "other",
        json!({ "internal_hosts": [{ "prefix": "loki", "service": "gate", "port": 1 }] }),
    );
    assert_eq!(
        check(&[observability(), again]),
        Err(Refusal::TakenHost("other".into(), "loki".into()))
    );
}

#[test]
fn a_prefix_the_ca_does_not_sign_or_a_bad_service_or_port_is_refused() {
    for (prefix, service, port) in [
        ("lakegate", "gate", 1),
        ("dolt", "gate", 1),
        ("grafana", "gate", 1),
        ("mimir.", "gate", 1),
        ("mimir", "-gate", 1),
        ("mimir", "gate", 0),
    ] {
        let m = module(
            "x",
            json!({ "internal_hosts": [{ "prefix": prefix, "service": service, "port": port }] }),
        );
        assert_eq!(
            check(&[m]),
            Err(Refusal::BadHost("x".into(), prefix.into())),
            "{prefix} {service} {port}"
        );
    }
}

#[test]
fn a_capability_has_a_name_a_version_and_few_properties() {
    for c in [
        json!({ "name": "Metrics", "version": 1 }),
        json!({ "name": "metrics", "version": 0 }),
    ] {
        let m = module("x", json!({ "capabilities": [c] }));
        assert_eq!(check(&[m]), Err(Refusal::BadCapability("x".into())));
    }
    let twice = json!([{ "name": "lake", "version": 1 }, { "name": "lake", "version": 1 }]);
    let m = module("x", json!({ "capabilities": twice }));
    assert_eq!(check(&[m]), Err(Refusal::BadCapability("x".into())));
    let big: serde_json::Map<String, serde_json::Value> =
        (0..33).map(|i| (format!("k{i}"), json!(i))).collect();
    let m = module(
        "x",
        json!({ "capabilities": [{ "name": "lake", "version": 1, "properties": big }] }),
    );
    assert_eq!(check(&[m]), Err(Refusal::BadCapability("x".into())));
}

#[test]
fn the_metrics_url_comes_from_the_capability_never_a_module_name() {
    assert_eq!(
        metrics_url(&[observability()], "qd-app"),
        Some("https://mimir.qd-app/prometheus".into())
    );
    assert_eq!(metrics_url(&[], "qd-app"), None);
    for props in [
        json!({ "host-prefix": "grafana", "query-path": "/prometheus" }),
        json!({ "host-prefix": "mimir", "query-path": "prometheus" }),
        json!({ "host-prefix": "mimir", "query-path": "/../x" }),
        json!({ "host-prefix": "mimir" }),
    ] {
        let m = module(
            "observability",
            json!({ "capabilities": [{ "name": "metrics", "version": 1, "properties": props }] }),
        );
        assert_eq!(metrics_url(&[m], "qd-app"), None, "{props}");
    }
    let v2 = module(
        "observability",
        json!({ "capabilities": [{ "name": "metrics", "version": 2,
            "properties": { "host-prefix": "mimir", "query-path": "/prometheus" } }] }),
    );
    assert_eq!(metrics_url(&[v2], "qd-app"), None);
    assert_eq!(metrics_url(&[observability()], ""), None);
}
