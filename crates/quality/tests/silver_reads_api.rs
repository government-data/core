//! The silver reads route (decision 0089's amendment): with the rules
//! service's machine token, a person's query that read silver becomes one
//! row per dataset; a report sent again adds nothing; a report that is not
//! the rules service's shape, or without a token, records nothing; an
//! audit that does not answer is a 503, so the report is sent again.
//! Driven without a socket. Synthetic names only.

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use quality::machine_tokens::{MachineCaller, MachineTokens};
use quality::silver_reads_api::{routes, SilverRead, SilverReadLog, PATH};
use serde_json::{json, Value};
use tower::ServiceExt;

const PERSON: &str = "00000000-0000-4000-8000-0000000000a1";

struct Tokens;
impl MachineTokens for Tokens {
    fn client(&self, token: &str) -> Option<MachineCaller> {
        (token == "rules-merge").then(|| MachineCaller {
            client: "engine-trino".into(),
            machine: None,
        })
    }
}

/// Keeps each read once by query and dataset; fails when `down`.
#[derive(Default)]
struct Log {
    kept: Mutex<Vec<SilverRead>>,
    down: bool,
}

#[async_trait::async_trait]
impl SilverReadLog for Log {
    async fn record(&self, read: &SilverRead) -> Result<bool, String> {
        if self.down {
            return Err("down".into());
        }
        let mut kept = self.kept.lock().unwrap();
        let seen = kept
            .iter()
            .any(|r| r.query_id == read.query_id && r.dataset == read.dataset);
        if !seen {
            kept.push(read.clone());
        }
        Ok(!seen)
    }
}

fn report() -> Value {
    json!({
        "query_id": "20261201_080000_00001_abcde",
        "user": format!("person-{PERSON}"),
        "created_at": "2026-12-01T08:00:00.123Z",
        "statement_digest": "ab".repeat(32),
        "rows": 42,
        "client_address": "198.51.100.4",
        "source": "Apache Superset",
        "reads": [
            {"dataset": "loans", "columns": ["kind", "amount"]},
            {"dataset": "savings", "columns": ["kind"]},
            {"dataset": "loans", "columns": ["amount", "branch"]}
        ]
    })
}

async fn send(log: Arc<Log>, token: Option<&str>, body: &Value) -> (StatusCode, Value) {
    let mut req = Request::post(PATH).header("content-type", "application/json");
    if let Some(t) = token {
        req = req.header("authorization", format!("Bearer {t}"));
    }
    let res = routes(Arc::new(Tokens), log)
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn a_query_s_read_is_one_row_per_dataset_and_once() {
    let log = Arc::new(Log::default());
    let (status, body) = send(log.clone(), Some("rules-merge"), &report()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"recorded": 2, "already": 0}));
    let (_, again) = send(log.clone(), Some("rules-merge"), &report()).await;
    assert_eq!(again, json!({"recorded": 0, "already": 2}));
    let kept = log.kept.lock().unwrap();
    assert_eq!(kept.len(), 2);
    let loans = &kept[0];
    assert_eq!(
        (loans.account.as_str(), loans.dataset.as_str()),
        (PERSON, "loans")
    );
    assert_eq!(loans.reporter, "engine-trino");
    assert_eq!(loans.columns, ["kind", "amount", "branch"]);
    assert_eq!((loans.rows, loans.ip.as_str()), (42, "198.51.100.4"));
    assert_eq!(loans.source.as_deref(), Some("Apache Superset"));
    let at = loans.at.duration_since(std::time::UNIX_EPOCH).unwrap();
    assert_eq!(at.as_millis(), 1_796_112_000_123);
}

#[tokio::test]
async fn no_token_or_a_report_of_another_shape_records_nothing() {
    let log = Arc::new(Log::default());
    assert_eq!(
        send(log.clone(), None, &report()).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(log.clone(), Some("other"), &report()).await.0,
        StatusCode::UNAUTHORIZED
    );
    let bad: [(&str, Value); 7] = [
        ("user", json!("job_rules_loans")),
        ("user", json!("person-Ana")),
        ("statement_digest", json!("SELECT 1")),
        ("query_id", json!("1; DROP")),
        ("created_at", json!("yesterday")),
        ("reads", json!([])),
        ("reads", json!([{"dataset": "../loans", "columns": []}])),
    ];
    for (field, value) in bad {
        let mut r = report();
        r[field] = value;
        let (status, body) = send(log.clone(), Some("rules-merge"), &r).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}");
        assert_eq!(body["error"], "invalid_report");
    }
    let mut text = report();
    text["statement"] = json!("SELECT secret FROM loans_silver.t");
    assert_eq!(
        send(log.clone(), Some("rules-merge"), &text).await.0,
        StatusCode::BAD_REQUEST,
        "a statement's text is refused, not kept"
    );
    assert!(log.kept.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_audit_that_does_not_answer_is_a_503() {
    let log = Arc::new(Log {
        down: true,
        ..Log::default()
    });
    let (status, body) = send(log, Some("rules-merge"), &report()).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "audit_unavailable");
}
