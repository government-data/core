use std::os::unix::fs::PermissionsExt;

use auth_gateway::ServiceTokens;
use infrastructure::service_tokens::PgServiceTokens;

use super::*;

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_string()).collect()
}

#[test]
fn parses_the_account_and_refuses_one_with_no_policy() {
    let a = parse(&args(&[
        "--name",
        "demo",
        "--policy",
        "quality-steward",
        "--policy",
        "quality-steward",
        "--token-file",
        "/run/demo.token",
    ]))
    .unwrap();
    assert_eq!(a.name, "demo");
    assert_eq!(a.policies, ["quality-steward"]);
    assert!(!a.rotate && a.owner.is_none());
    for bad in [
        &["--name", "demo", "--token-file", "/t"][..],
        &["--policy", "quality-viewer", "--token-file", "/t"],
        &["--name", "demo", "--policy", "quality-viewer"],
        &[
            "--name",
            " ",
            "--policy",
            "quality-viewer",
            "--token-file",
            "/t",
        ],
        &[
            "--name",
            "demo",
            "--policy",
            "quality-viewer",
            "--token-file",
            "/t",
            "--x",
        ],
    ] {
        assert_eq!(parse(&args(bad)), Err(USAGE), "{bad:?}");
    }
}

async fn attached(pool: &PgPool, name: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT a.policy FROM iam_attachments a JOIN service_accounts s ON s.id = a.principal_id \
         WHERE a.principal_kind = 'service_account' AND s.name = $1 ORDER BY a.policy",
    )
    .bind(name)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Made once, its token in a 0600 file; again, nothing changes while the
/// file's token works; `--rotate` or a lost file gives a new one, and the
/// old one stops working. Nothing is printed but where the token is.
#[tokio::test]
async fn an_account_is_made_once_and_its_token_kept_until_rotated() {
    let db = testkit::spawn_test_db().await;
    let pool = db.pool.clone();
    let none = Args {
        name: "demo".into(),
        policies: vec!["quality-steward".into()],
        token_file: std::env::temp_dir().join(format!("qd-sa-{}.token", std::process::id())),
        rotate: false,
        owner: None,
    };
    let refused = ensure(&pool, &none, &ServiceTokenMint).await.unwrap_err();
    assert!(refused.to_string().contains("admin-access"), "{refused}");
    sqlx::query("INSERT INTO admin_users (email, password_hash) VALUES ('first@example.com', 'x')")
        .execute(&pool)
        .await
        .unwrap();
    let unknown = Args {
        policies: vec!["no-such".into()],
        ..none.clone()
    };
    assert!(ensure(&pool, &unknown, &ServiceTokenMint).await.is_err());

    let path = none.token_file.clone();
    assert_eq!(
        ensure(&pool, &none, &ServiceTokenMint).await.unwrap(),
        Outcome::Created
    );
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let first = std::fs::read_to_string(&path).unwrap();
    let tokens = PgServiceTokens::new(pool.clone());
    assert!(tokens.verify(first.trim()).await.unwrap().is_some());
    assert_eq!(attached(&pool, "demo").await, ["quality-steward"]);

    let more = Args {
        policies: vec!["quality-analyst".into(), "quality-steward".into()],
        ..none.clone()
    };
    assert_eq!(
        ensure(&pool, &more, &ServiceTokenMint).await.unwrap(),
        Outcome::Kept
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), first);
    assert_eq!(
        attached(&pool, "demo").await,
        ["quality-analyst", "quality-steward"]
    );

    let rotate = Args {
        rotate: true,
        ..none.clone()
    };
    assert_eq!(
        ensure(&pool, &rotate, &ServiceTokenMint).await.unwrap(),
        Outcome::Rotated
    );
    let second = std::fs::read_to_string(&path).unwrap();
    assert_ne!(second, first);
    assert!(tokens.verify(first.trim()).await.unwrap().is_none());
    assert!(tokens.verify(second.trim()).await.unwrap().is_some());

    std::fs::remove_file(&path).unwrap();
    assert_eq!(
        ensure(&pool, &none, &ServiceTokenMint).await.unwrap(),
        Outcome::Rotated
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM service_accounts")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    let line = line(Outcome::Rotated, "demo", &path);
    let third = std::fs::read_to_string(&path).unwrap();
    assert!(!line.contains(third.trim()));
    std::fs::remove_file(&path).unwrap();
}
