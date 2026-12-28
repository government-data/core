//! The session service's tests.

use super::*;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use domain::RepositoryError;

#[derive(Default)]
struct InMemorySessions {
    rows: Mutex<HashMap<String, Session>>,
}

#[async_trait::async_trait]
impl SessionRepository for InMemorySessions {
    async fn insert(&self, session: &Session) -> Result<(), RepositoryError> {
        self.rows
            .lock()
            .unwrap()
            .insert(session.token.as_str().to_string(), session.clone());
        Ok(())
    }
    async fn find(&self, token: &SessionToken) -> Result<Option<Session>, RepositoryError> {
        Ok(self.rows.lock().unwrap().get(token.as_str()).cloned())
    }
    async fn touch(
        &self,
        token: &SessionToken,
        last_seen_at: SystemTime,
    ) -> Result<(), RepositoryError> {
        if let Some(row) = self.rows.lock().unwrap().get_mut(token.as_str()) {
            row.last_seen_at = last_seen_at;
        }
        Ok(())
    }
    async fn delete(&self, token: &SessionToken) -> Result<(), RepositoryError> {
        self.rows.lock().unwrap().remove(token.as_str());
        Ok(())
    }
    async fn of_admin(&self, admin: &AdminId) -> Result<Vec<Session>, RepositoryError> {
        let rows = self.rows.lock().unwrap();
        Ok(rows
            .values()
            .filter(|s| &s.admin_id == admin)
            .cloned()
            .collect())
    }
}

// A generator that hands out sequential, predictable tokens so tests can
// assert rotation actually changes them.
#[derive(Default)]
struct SequentialTokens {
    next: Mutex<u64>,
}

impl SessionTokenGenerator for SequentialTokens {
    fn generate_session_token(&self) -> SessionToken {
        let mut n = self.next.lock().unwrap();
        *n += 1;
        SessionToken::from_raw(format!("session-{n}"))
    }
    fn generate_csrf_token(&self) -> CsrfToken {
        let mut n = self.next.lock().unwrap();
        *n += 1;
        CsrfToken::from_raw(format!("csrf-{n}"))
    }
}

struct FixedClock(Mutex<SystemTime>);
impl Clock for FixedClock {
    fn now(&self) -> SystemTime {
        *self.0.lock().unwrap()
    }
}

fn service(now: SystemTime, policy: SessionPolicy) -> (SessionService, Arc<InMemorySessions>) {
    let sessions = Arc::new(InMemorySessions::default());
    let svc = SessionService::new(
        sessions.clone(),
        Arc::new(SequentialTokens::default()),
        Arc::new(FixedClock(Mutex::new(now))),
        policy,
    );
    (svc, sessions)
}

#[tokio::test]
async fn start_then_authenticate_round_trips() {
    let (svc, _) = service(SystemTime::UNIX_EPOCH, SessionPolicy::recommended());
    let issued = svc
        .start(AdminId::new("admin-1"), Role::admin())
        .await
        .unwrap();

    let authenticated = svc.authenticate(&issued.token).await.unwrap();
    assert_eq!(authenticated.admin_id, AdminId::new("admin-1"));
    assert_eq!(authenticated.role, Role::admin());
    assert!(authenticated.csrf_token.verify(issued.csrf_token.as_str()));
}

#[derive(Default)]
struct Seen(Mutex<Vec<AdminId>>);

#[async_trait::async_trait]
impl SignInHook for Seen {
    async fn signed_in(&self, admin_id: &AdminId) {
        self.0.lock().unwrap().push(admin_id.clone());
    }
}

#[tokio::test]
async fn a_sign_in_runs_the_hook_once_for_its_account() {
    let (svc, _) = service(SystemTime::UNIX_EPOCH, SessionPolicy::recommended());
    let seen = Arc::new(Seen::default());
    let svc = svc.with_sign_in(seen.clone());
    let issued = svc
        .start(AdminId::new("admin-1"), Role::admin())
        .await
        .unwrap();
    svc.rotate(&issued.token).await.unwrap();
    assert_eq!(*seen.0.lock().unwrap(), [AdminId::new("admin-1")]);
}

#[tokio::test]
async fn unknown_token_is_not_found() {
    let (svc, _) = service(SystemTime::UNIX_EPOCH, SessionPolicy::recommended());
    let err = svc
        .authenticate(&SessionToken::from_raw("nope"))
        .await
        .unwrap_err();
    assert!(matches!(err, SessionError::NotFound));
}

#[tokio::test]
async fn expired_session_is_rejected_and_cleaned_up() {
    let now = SystemTime::UNIX_EPOCH;
    let policy = SessionPolicy {
        idle_timeout: Duration::from_secs(10),
        absolute_timeout: Duration::from_secs(3600),
    };
    let sessions = Arc::new(InMemorySessions::default());
    let clock = Arc::new(FixedClock(Mutex::new(now)));
    let svc = SessionService::new(
        sessions.clone(),
        Arc::new(SequentialTokens::default()),
        clock.clone(),
        policy,
    );

    let issued = svc
        .start(AdminId::new("admin-1"), Role::admin())
        .await
        .unwrap();

    // Advance past the idle timeout.
    *clock.0.lock().unwrap() = now + Duration::from_secs(11);
    let err = svc.authenticate(&issued.token).await.unwrap_err();
    assert!(matches!(err, SessionError::Expired));

    // The expired session was removed as a side effect.
    assert!(sessions.find(&issued.token).await.unwrap().is_none());
}

#[tokio::test]
async fn an_idle_window_changed_by_the_settings_reaches_open_sessions() {
    let now = SystemTime::UNIX_EPOCH;
    let clock = Arc::new(FixedClock(Mutex::new(now)));
    let svc = SessionService::new(
        Arc::new(InMemorySessions::default()),
        Arc::new(SequentialTokens::default()),
        clock.clone(),
        SessionPolicy {
            idle_timeout: Duration::from_secs(60),
            absolute_timeout: Duration::from_secs(3600),
        },
    );
    let issued = svc
        .start(AdminId::new("admin-1"), Role::admin())
        .await
        .unwrap();
    // A clone holds the same rules: what the settings change.
    svc.clone().policy_slot().set(SessionPolicy {
        idle_timeout: Duration::from_secs(600),
        absolute_timeout: Duration::from_secs(3600),
    });
    *clock.0.lock().unwrap() = now + Duration::from_secs(300);
    assert!(
        svc.authenticate(&issued.token).await.is_ok(),
        "five minutes idle: alive under the new ten-minute window"
    );
}

#[test]
fn a_session_lasts_a_working_day_by_default() {
    let p = SessionPolicy::recommended();
    assert_eq!(p.idle_timeout, Duration::from_secs(8 * 3600));
    assert_eq!(p.absolute_timeout, Duration::from_secs(12 * 3600));
}

#[tokio::test]
async fn csrf_verification_requires_matching_header() {
    let (svc, _) = service(SystemTime::UNIX_EPOCH, SessionPolicy::recommended());
    let issued = svc
        .start(AdminId::new("admin-1"), Role::admin())
        .await
        .unwrap();
    let authenticated = svc.authenticate(&issued.token).await.unwrap();

    assert!(svc
        .verify_csrf(&authenticated, Some(issued.csrf_token.as_str()))
        .is_ok());
    assert!(matches!(
        svc.verify_csrf(&authenticated, Some("wrong")),
        Err(SessionError::CsrfMismatch)
    ));
    assert!(matches!(
        svc.verify_csrf(&authenticated, None),
        Err(SessionError::CsrfMismatch)
    ));
}

#[tokio::test]
async fn rotate_issues_a_new_token_and_kills_the_old_one() {
    let (svc, sessions) = service(SystemTime::UNIX_EPOCH, SessionPolicy::recommended());
    let issued = svc
        .start(AdminId::new("admin-1"), Role::admin())
        .await
        .unwrap();

    let rotated = svc.rotate(&issued.token).await.unwrap();
    assert_ne!(rotated.token, issued.token);

    // The old token is dead...
    assert!(sessions.find(&issued.token).await.unwrap().is_none());
    // ...and the new one authenticates as the same admin.
    let authenticated = svc.authenticate(&rotated.token).await.unwrap();
    assert_eq!(authenticated.admin_id, AdminId::new("admin-1"));
}

#[tokio::test]
async fn revoke_deletes_the_session() {
    let (svc, sessions) = service(SystemTime::UNIX_EPOCH, SessionPolicy::recommended());
    let issued = svc
        .start(AdminId::new("admin-1"), Role::admin())
        .await
        .unwrap();

    svc.revoke(&issued.token).await.unwrap();
    assert!(sessions.find(&issued.token).await.unwrap().is_none());
    assert!(matches!(
        svc.authenticate(&issued.token).await.unwrap_err(),
        SessionError::NotFound
    ));
}

#[tokio::test]
async fn a_person_is_signed_in_while_one_session_of_theirs_lives() {
    let now = SystemTime::UNIX_EPOCH;
    let clock = Arc::new(FixedClock(Mutex::new(now)));
    let svc = SessionService::new(
        Arc::new(InMemorySessions::default()),
        Arc::new(SequentialTokens::default()),
        clock.clone(),
        SessionPolicy {
            idle_timeout: Duration::from_secs(60),
            absolute_timeout: Duration::from_secs(3600),
        },
    );
    let (ana, bruno) = (AdminId::new("ana"), AdminId::new("bruno"));
    assert!(!svc.signed_in(&ana).await.unwrap(), "never signed in");

    let first = svc.start(ana.clone(), Role::admin()).await.unwrap();
    *clock.0.lock().unwrap() = now + Duration::from_secs(30);
    let second = svc.start(ana.clone(), Role::admin()).await.unwrap();
    assert!(svc.signed_in(&ana).await.unwrap());
    assert!(!svc.signed_in(&bruno).await.unwrap(), "another person's");

    // The first idle past its window, the second still alive.
    *clock.0.lock().unwrap() = now + Duration::from_secs(70);
    assert!(svc.signed_in(&ana).await.unwrap());

    svc.revoke(&second.token).await.unwrap();
    assert!(!svc.signed_in(&ana).await.unwrap(), "signed out everywhere");
    let _ = first;
}

#[tokio::test]
async fn status_reports_the_deadlines_without_sliding_the_idle_window() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let policy = SessionPolicy {
        idle_timeout: Duration::from_secs(60),
        absolute_timeout: Duration::from_secs(3600),
    };
    let sessions = Arc::new(InMemorySessions::default());
    let clock = Arc::new(FixedClock(Mutex::new(now)));
    let svc = SessionService::new(
        sessions.clone(),
        Arc::new(SequentialTokens::default()),
        clock.clone(),
        policy,
    );
    let issued = svc
        .start(AdminId::new("admin-1"), Role::admin())
        .await
        .unwrap();

    *clock.0.lock().unwrap() = now + Duration::from_secs(40);
    let status = svc.status(&issued.token).await.unwrap();
    assert_eq!(status.idle_expires_at, now + Duration::from_secs(60));
    assert_eq!(status.absolute_expires_at, now + Duration::from_secs(3600));
    assert_eq!(status.idle_timeout, Duration::from_secs(60));
    assert_eq!(status.now, now + Duration::from_secs(40));
    // Asking did not use the session: its last use is still the sign-in.
    let row = sessions.find(&issued.token).await.unwrap().unwrap();
    assert_eq!(row.last_seen_at, now);

    // Asked again past the idle window: gone, and removed.
    *clock.0.lock().unwrap() = now + Duration::from_secs(61);
    let err = svc.status(&issued.token).await.unwrap_err();
    assert!(matches!(err, SessionError::Expired));
    assert!(sessions.find(&issued.token).await.unwrap().is_none());
}

#[tokio::test]
async fn status_caps_the_idle_deadline_at_the_absolute_one() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let policy = SessionPolicy {
        idle_timeout: Duration::from_secs(600),
        absolute_timeout: Duration::from_secs(900),
    };
    let clock = Arc::new(FixedClock(Mutex::new(now)));
    let svc = SessionService::new(
        Arc::new(InMemorySessions::default()),
        Arc::new(SequentialTokens::default()),
        clock.clone(),
        policy,
    );
    let issued = svc
        .start(AdminId::new("admin-1"), Role::admin())
        .await
        .unwrap();
    *clock.0.lock().unwrap() = now + Duration::from_secs(500);
    svc.authenticate(&issued.token).await.unwrap();
    let status = svc.status(&issued.token).await.unwrap();
    assert_eq!(status.idle_expires_at, now + Duration::from_secs(900));
}

#[tokio::test]
async fn status_of_an_unknown_token_is_not_found() {
    let (svc, _) = service(SystemTime::UNIX_EPOCH, SessionPolicy::recommended());
    let err = svc
        .status(&SessionToken::from_raw("nope"))
        .await
        .unwrap_err();
    assert!(matches!(err, SessionError::NotFound));
}

#[tokio::test]
async fn identify_names_the_person_without_sliding_the_idle_window() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let policy = SessionPolicy {
        idle_timeout: Duration::from_secs(60),
        absolute_timeout: Duration::from_secs(3600),
    };
    let sessions = Arc::new(InMemorySessions::default());
    let clock = Arc::new(FixedClock(Mutex::new(now)));
    let svc = SessionService::new(
        sessions.clone(),
        Arc::new(SequentialTokens::default()),
        clock.clone(),
        policy,
    );
    let issued = svc
        .start(AdminId::new("admin-1"), Role::admin())
        .await
        .unwrap();
    *clock.0.lock().unwrap() = now + Duration::from_secs(40);
    let who = svc.identify(&issued.token).await.unwrap();
    assert_eq!(who.admin_id, AdminId::new("admin-1"));
    let row = sessions.find(&issued.token).await.unwrap().unwrap();
    assert_eq!(row.last_seen_at, now);
    // Past the idle window (the stream did not keep it alive): gone.
    *clock.0.lock().unwrap() = now + Duration::from_secs(61);
    assert!(matches!(
        svc.identify(&issued.token).await,
        Err(SessionError::Expired)
    ));
}
