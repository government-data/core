//! [`PgDirectoryAccounts`]' side of the directory recheck: a directory
//! sign-in keeps the person's DN, `signed_in` lists the directory accounts
//! with a live session, `set_role` reaches their sessions and `sign_out`
//! ends them. Needs Docker.

use std::time::{Duration, SystemTime};

use auth_gateway::{
    CsrfToken, DirectoryAccounts, DirectoryUser, Session, SessionRepository, SessionToken,
};
use domain::{Email, Role};
use infrastructure::{PgDirectoryAccounts, PgSessionRepository};

const DN: &str = "CN=Ana,OU=Personas,DC=corp";

fn ana() -> DirectoryUser {
    DirectoryUser {
        username: "ana".into(),
        email: Email::parse("ana@corp.example").unwrap(),
        display_name: Some("Ana".into()),
        groups: Vec::new(),
        dn: DN.into(),
    }
}

async fn open_session(pool: &sqlx::PgPool, id: &domain::AdminId, token: &str, expires_in: i64) {
    let now = SystemTime::now();
    let absolute = if expires_in >= 0 {
        now + Duration::from_secs(expires_in as u64)
    } else {
        now - Duration::from_secs((-expires_in) as u64)
    };
    PgSessionRepository::new(pool.clone())
        .insert(&Session {
            token: SessionToken::from_raw(token),
            admin_id: id.clone(),
            role: Role::admin(),
            csrf_token: CsrfToken::from_raw(format!("csrf-{token}")),
            created_at: now,
            absolute_expires_at: absolute,
            last_seen_at: now,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn the_recheck_sees_live_sessions_changes_their_role_and_ends_them() {
    let db = testkit::spawn_test_db().await;
    let accounts = PgDirectoryAccounts::new(db.pool.clone());
    let account = accounts.upsert(&ana(), &Role::admin()).await.unwrap();

    assert!(
        accounts.signed_in().await.unwrap().is_empty(),
        "no session yet"
    );
    open_session(&db.pool, &account.id, "expired", -60).await;
    assert!(
        accounts.signed_in().await.unwrap().is_empty(),
        "an expired session does not count"
    );
    open_session(&db.pool, &account.id, "live-1", 3600).await;
    open_session(&db.pool, &account.id, "live-2", 3600).await;
    let listed = accounts.signed_in().await.unwrap();
    assert_eq!(listed.len(), 1, "one entry per account: {listed:?}");
    assert_eq!(listed[0].id, account.id);
    assert_eq!(listed[0].dn, DN);
    assert_eq!(listed[0].role, Role::admin());

    let user = Role::parse("user").unwrap();
    accounts.set_role(&account.id, &user).await.unwrap();
    let sessions = PgSessionRepository::new(db.pool.clone());
    let live = sessions
        .find(&SessionToken::from_raw("live-1"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(live.role, user, "the open session has the new role");
    assert_eq!(accounts.signed_in().await.unwrap()[0].role, user);

    accounts.sign_out(&account.id).await.unwrap();
    for token in ["live-1", "live-2"] {
        assert!(sessions
            .find(&SessionToken::from_raw(token))
            .await
            .unwrap()
            .is_none());
    }
}

#[tokio::test]
async fn a_local_account_is_never_listed_for_the_recheck() {
    use auth_gateway::{AdminRepository, NewAdmin, PasswordHash};
    let db = testkit::spawn_test_db().await;
    let id = infrastructure::PgAdminRepository::new(db.pool.clone())
        .insert(&NewAdmin {
            email: Email::parse("local@corp.example").unwrap(),
            password_hash: PasswordHash::from_encoded("hash-1"),
            role: Role::admin(),
        })
        .await
        .unwrap();
    open_session(&db.pool, &id, "local", 3600).await;
    assert!(PgDirectoryAccounts::new(db.pool.clone())
        .signed_in()
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn a_pending_invitation_is_taken_over_and_an_active_local_account_is_not() {
    use auth_gateway::{AdminRepository, NewAdmin, PasswordHash};
    let db = testkit::spawn_test_db().await;
    let admins = infrastructure::PgAdminRepository::new(db.pool.clone());
    let accounts = PgDirectoryAccounts::new(db.pool.clone());
    let user = Role::parse("user").unwrap();

    let invited = admins
        .insert(&NewAdmin {
            email: Email::parse("ana@corp.example").unwrap(),
            password_hash: PasswordHash::pending_activation(),
            role: user.clone(),
        })
        .await
        .unwrap();
    let taken = accounts.upsert(&ana(), &user).await.unwrap();
    assert_eq!(taken.id, invited, "the invitation's account, same id");
    assert!(taken.password_hash.is_directory_managed());

    let mut local = ana();
    local.email = Email::parse("local@corp.example").unwrap();
    admins
        .insert(&NewAdmin {
            email: local.email.clone(),
            password_hash: PasswordHash::from_encoded("hash-1"),
            role: Role::admin(),
        })
        .await
        .unwrap();
    assert!(matches!(
        accounts.upsert(&local, &user).await,
        Err(domain::RepositoryError::EmailTaken)
    ));
}
