//! What a new machine is installed with (0029, 0066 step 11), end to end:
//! the real routes and use cases on PostgreSQL, the files embedded at build
//! and a CA made in the test. The script and the CA are anyone's, with the
//! hashes the join command holds; the machine joins once with its token.
//! Nothing of the token is answered or logged. Needs Docker.

use std::sync::Arc;
use std::time::Duration;

mod machine_certs;

use application::MachinesService;
use auth_gateway::MachineRole;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use infrastructure::ca::{Ca, DEFAULT_CA_VALIDITY};
use infrastructure::machines::{sha256_hex, JOIN_SCRIPT, LAKE_TOOL};
use infrastructure::{
    EmbeddedInstallFiles, PgAuditRepository, PgMachines, RingJoinTokenMint, SystemClock,
};
use machine_certs::{admin, csr, key, origin};
use serde_json::json;
use tower::ServiceExt;

/// A response's status, its SHA-256 header and its body.
type Answer = (StatusCode, String, String);

async fn get(app: &axum::Router, uri: &str, auth: Option<&str>) -> Answer {
    let mut request = Request::get(uri).header("x-forwarded-for", "203.0.113.9");
    if let Some(auth) = auth {
        request = request.header("authorization", auth);
    }
    let response = app.clone().oneshot(request.body(Body::empty()).unwrap());
    let response = response.await.unwrap();
    let status = response.status();
    let sha = response.headers().get("x-content-sha256");
    let sha = sha
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await;
    (
        status,
        sha,
        String::from_utf8(bytes.unwrap().to_vec()).unwrap(),
    )
}

async fn join(app: &axum::Router, token: &str, name: &str) -> StatusCode {
    let body = json!({ "token": token, "name": name, "csr": csr(&key()) });
    let request = Request::post("/install/join")
        .header("x-forwarded-for", "203.0.113.9")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    app.clone().oneshot(request).await.unwrap().status()
}

#[test]
fn a_machine_gets_the_script_the_ca_and_the_agent_and_joins_once() {
    let mut tokens = Vec::new();
    let lines = logging::json_lines("server", || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        tokens = runtime.block_on(scenario());
    });
    assert!(lines.len() >= 5, "a line per request: {}", lines.len());
    let logged = serde_json::to_string(&lines).unwrap();
    for token in &tokens {
        assert!(!logged.contains(token.as_str()), "a token was logged");
        assert!(!logged.contains(&token[4..]), "part of a token was logged");
    }
}

/// The machines' use cases with the installation files, the CA and the
/// node agent `node`.
fn service(db: &testkit::TestDb, made: &infrastructure::ca::NewCa, node: &[u8]) -> MachinesService {
    let pg = Arc::new(PgMachines::new(db.pool.clone()));
    let node_sha = sha256_hex(node);
    let files = EmbeddedInstallFiles::new(Some(&made.cert_pem))
        .unwrap()
        .with_node_sha256(&node_sha);
    MachinesService::new(
        pg.clone(),
        Arc::new(RingJoinTokenMint::new()),
        Arc::new(PgAuditRepository::new(db.pool.clone())),
        Arc::new(SystemClock),
    )
    .with_signer(Arc::new(Ca::load(&made.cert_pem, &made.key_pem).unwrap()))
    .with_install(Arc::new(files), "https://qd.example")
    .with_join_agent(
        Some("qd-master"),
        Some(application::NodeBinary {
            bytes: Arc::new(node.to_vec()),
            sha256: node_sha,
        }),
    )
}

/// The whole scenario; the tokens it used, to look for in the log.
async fn scenario() -> Vec<String> {
    let db = testkit::spawn_test_db().await;
    let made = Ca::create("test", DEFAULT_CA_VALIDITY).unwrap();
    let node = b"an invented node agent".to_vec();
    let node_sha = sha256_hex(&node);
    let machines = service(&db, &made, &node);
    let limit = api::rate_limit::RateLimitConfig {
        max_requests: 100,
        window: Duration::from_secs(60),
    };
    let app = api::machines::install::routes(machines.clone())
        .merge(api::machines::join::routes(machines.clone(), limit))
        .layer(axum::middleware::from_fn(api::telemetry::request_context));
    let (by, from) = (admin(), origin());
    let issued = machines.issue_join_token(MachineRole::LakeReplica, &by, &from);
    let issued = issued.await.unwrap();
    let command = machines.join_command(&issued).unwrap();

    // The script and the CA, for anyone, with the command's hashes.
    let (status, sha, script) = get(&app, "/install/join.sh", None).await;
    let filled = JOIN_SCRIPT
        .replace("@QD_NODE_SHA256@", &node_sha)
        .replace("@QD_LAKE_TOOL_SHA256@", &sha256_hex(LAKE_TOOL.as_bytes()));
    assert_eq!((status, script.as_str()), (StatusCode::OK, filled.as_str()));
    assert_eq!(sha, sha256_hex(script.as_bytes()));
    assert_eq!(sha, command.script_sha256);
    // The node agent, for anyone, with the hash the script names.
    let (status, sha, _) = get(&app, "/install/qd-node", None).await;
    assert_eq!((status, sha.as_str()), (StatusCode::OK, node_sha.as_str()));
    assert!(script.contains(&format!("QD_NODE_SHA256={node_sha}\n")));
    let (status, sha, ca) = get(&app, "/install/ca.crt", None).await;
    assert_eq!(
        (status, ca.as_str()),
        (StatusCode::OK, made.cert_pem.as_str())
    );
    assert_eq!(sha, command.ca_sha256);
    // The fingerprint the node agent checks the join's CA against.
    assert_eq!(sha, node_agent::cert::fingerprint(&ca).unwrap());
    assert!(command.command.contains(&format!("--ca-sha256 '{sha}'")));
    assert!(command
        .command
        .contains("'https://qd.example/api/install/join.sh'"));

    // The machine joins with its token, once.
    let token = issued.token.clone();
    assert_eq!(join(&app, &token, "replica-7").await, StatusCode::CREATED);
    assert_ne!(join(&app, &token, "replica-8").await, StatusCode::CREATED);
    vec![token]
}
