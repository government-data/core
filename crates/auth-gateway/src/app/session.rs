//! Session use cases: issue a session after login, authenticate an inbound
//! session token on every subsequent request, verify CSRF on mutations, rotate
//! a session without a fresh login, and revoke one on logout.
//!
//! [`SessionService`] holds no knowledge of HTTP or storage — the composition
//! root decides which adapters back the [`SessionRepository`] and
//! [`SessionTokenGenerator`] ports.

use std::sync::Arc;
use std::time::SystemTime;

use crate::{
    CsrfToken, Session, SessionPolicy, SessionRepository, SessionToken, SessionTokenGenerator,
};
use domain::{AdminId, Clock, Role};

/// A freshly issued session, as returned to the delivery layer so it can set
/// the session and CSRF cookies.
#[derive(Debug, Clone)]
pub struct IssuedSession {
    /// The bearer token to write into the (`HttpOnly`) session cookie.
    pub token: SessionToken,
    /// The CSRF token to write into the client-readable CSRF cookie.
    pub csrf_token: CsrfToken,
    /// The absolute deadline, so the delivery layer can cap the cookie's
    /// `Max-Age` at the same ceiling the server enforces.
    pub absolute_expires_at: SystemTime,
}

/// The session expiration rules, shared between the session service and the
/// settings that change them.
pub type SessionPolicySlot = domain::slot::Slot<SessionPolicy>;

/// The result of successfully authenticating an inbound session token.
#[derive(Debug, Clone)]
pub struct AuthenticatedSession {
    /// The admin this session belongs to.
    pub admin_id: AdminId,
    /// The admin's role, as of when this session was issued (see
    /// [`crate::Session::role`] for the snapshot-vs-live-lookup trade-off).
    pub role: Role,
    /// The session's CSRF token, to check against the request header on
    /// mutating requests.
    pub csrf_token: CsrfToken,
    /// When the person signed in (the session's creation or last rotation).
    pub signed_in_at: SystemTime,
}

/// Where a live session stands, read without using it
/// ([`SessionService::status`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionStatus {
    /// When it ends if nothing uses it again (never after `absolute_expires_at`).
    pub idle_expires_at: SystemTime,
    /// When it ends however much it is used.
    pub absolute_expires_at: SystemTime,
    /// The idle window in force (Settings → Platform, else the server's).
    pub idle_timeout: std::time::Duration,
    /// The instant this was read, so a caller can count what is left without
    /// trusting the browser's clock.
    pub now: SystemTime,
}

/// Why a session use case was rejected.
#[derive(Debug)]
pub enum SessionError {
    /// No session exists for the given token (never issued, already revoked,
    /// or already deleted after expiring).
    NotFound,
    /// A session exists but is past its idle or absolute deadline.
    Expired,
    /// The request was a mutation but the CSRF header was missing or did not
    /// match the session's CSRF token.
    CsrfMismatch,
    /// A service account's token was presented more often than its limit
    /// allows ([`SERVICE_TOKEN_LIMIT`]): try again after this long.
    RateLimited(std::time::Duration),
    /// An internal failure (storage). Never leaks specifics to the caller.
    Internal(String),
}

/// How often one service account's token may be presented (one access key,
/// valid or not), per process: an ETL landing many files keeps well under
/// it; a loop gone wrong, or someone trying secrets for a known key, gets
/// `429`. Beside Traefik's per-address limits.
pub const SERVICE_TOKEN_LIMIT: http_kit::rate_limit::RateLimitConfig =
    http_kit::rate_limit::RateLimitConfig {
        max_requests: 1200,
        window: std::time::Duration::from_secs(60),
    };

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("no such session"),
            Self::Expired => f.write_str("session expired"),
            Self::CsrfMismatch => f.write_str("csrf token missing or mismatched"),
            Self::RateLimited(after) => {
                write!(f, "too many requests, retry after {}s", after.as_secs())
            }
            Self::Internal(msg) => write!(f, "internal error: {msg}"),
        }
    }
}

impl std::error::Error for SessionError {}

fn internal(e: domain::RepositoryError) -> SessionError {
    SessionError::Internal(e.to_string())
}

/// What else happens when a person signs in: a module's own bookkeeping
/// (decision 0098: the person's advisor link, matched by e-mail). It is
/// awaited before the session is given, and handles its own failures: a
/// sign-in never fails because of it.
#[async_trait::async_trait]
pub trait SignInHook: Send + Sync {
    async fn signed_in(&self, admin_id: &AdminId);
}

/// What else happens when a person signs out on purpose (`/auth/logout`):
/// their form drafts go. Not run when a session merely ends. Handles its own
/// failures: a sign-out never fails because of it.
#[async_trait::async_trait]
pub trait SignOutHook: Send + Sync {
    async fn signed_out(&self, admin_id: &AdminId);
}

/// Application service for the session lifecycle.
///
/// Cloneable (everything inside is an `Arc` or `Copy`), so the delivery layer
/// can hold it as router/middleware state.
#[derive(Clone)]
pub struct SessionService {
    sessions: Arc<dyn SessionRepository>,
    tokens: Arc<dyn SessionTokenGenerator>,
    clock: Arc<dyn Clock>,
    /// Shared with the settings, which change it (Settings → Platform).
    policy: SessionPolicySlot,
    /// The service accounts' tokens (ADR 0016); without it, only cookies.
    service_tokens: Option<Arc<dyn crate::domain::ServiceTokens>>,
    /// Each access key's uses ([`SERVICE_TOKEN_LIMIT`]).
    service_limit: Arc<http_kit::rate_limit::RateLimiter>,
    sign_in: Option<Arc<dyn SignInHook>>,
    sign_out: Option<Arc<dyn SignOutHook>>,
}

impl std::fmt::Debug for SessionService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionService")
            .field("policy", &self.policy())
            .finish_non_exhaustive()
    }
}

impl SessionService {
    /// Assemble the service from its ports and the expiration policy.
    pub fn new(
        sessions: Arc<dyn SessionRepository>,
        tokens: Arc<dyn SessionTokenGenerator>,
        clock: Arc<dyn Clock>,
        policy: SessionPolicy,
    ) -> Self {
        Self {
            sessions,
            tokens,
            clock,
            policy: {
                let slot = SessionPolicySlot::default();
                slot.set(policy);
                slot
            },
            service_tokens: None,
            service_limit: Arc::new(http_kit::rate_limit::RateLimiter::new(SERVICE_TOKEN_LIMIT)),
            sign_in: None,
            sign_out: None,
        }
    }

    /// The expiration rules in force now.
    pub fn policy(&self) -> SessionPolicy {
        self.policy.get().unwrap_or_else(SessionPolicy::recommended)
    }

    /// Where the expiration rules live, for whoever changes them (the
    /// settings): every clone of this service sees the change at once.
    pub fn policy_slot(&self) -> SessionPolicySlot {
        self.policy.clone()
    }

    /// Also run `hook` at every sign-in.
    pub fn with_sign_in(mut self, hook: Arc<dyn SignInHook>) -> Self {
        self.sign_in = Some(hook);
        self
    }

    /// Also run `hook` at every explicit sign-out.
    pub fn with_sign_out(mut self, hook: Arc<dyn SignOutHook>) -> Self {
        self.sign_out = Some(hook);
        self
    }

    /// The person signed out on purpose: run the sign-out hook, if any.
    pub async fn signed_out(&self, admin_id: &AdminId) {
        if let Some(hook) = &self.sign_out {
            hook.signed_out(admin_id).await;
        }
    }

    /// Also accept service accounts' tokens (`Authorization: Bearer`).
    pub fn with_service_tokens(mut self, tokens: Arc<dyn crate::domain::ServiceTokens>) -> Self {
        self.service_tokens = Some(tokens);
        self
    }

    /// Another limit for the service accounts' tokens (tests).
    pub fn with_service_token_limit(
        mut self,
        limit: http_kit::rate_limit::RateLimitConfig,
    ) -> Self {
        self.service_limit = Arc::new(http_kit::rate_limit::RateLimiter::new(limit));
        self
    }

    /// Who a service account's token speaks for, if it is a live one.
    /// `Ok(None)` for a token that is not of that shape (nothing asked) or
    /// not live; [`SessionError::RateLimited`] past its access key's limit.
    pub async fn authenticate_service(
        &self,
        token: &str,
    ) -> Result<Option<crate::domain::ServicePrincipal>, SessionError> {
        let Some(tokens) = &self.service_tokens else {
            return Ok(None);
        };
        let Some(parsed) = crate::domain::parse_service_token(token) else {
            return Ok(None);
        };
        if let Err(limited) = self
            .service_limit
            .check(parsed.access_key, self.clock.now())
        {
            return Err(SessionError::RateLimited(limited.retry_after));
        }
        tokens
            .verify(token)
            .await
            .map_err(|e| SessionError::Internal(e.to_string()))
    }

    /// Issue a brand-new session for an already-authenticated admin.
    ///
    /// Called right after [`crate::app::LoginService::login`] succeeds — every
    /// login therefore gets a fresh, unguessable token pair rather than
    /// reusing anything from a prior session, which is the "rotate on login"
    /// requirement satisfied by construction.
    pub async fn start(
        &self,
        admin_id: AdminId,
        role: Role,
    ) -> Result<IssuedSession, SessionError> {
        if let Some(hook) = &self.sign_in {
            hook.signed_in(&admin_id).await;
        }
        self.issue(admin_id, role).await
    }

    /// A new session for `admin_id`, signed in already.
    async fn issue(&self, admin_id: AdminId, role: Role) -> Result<IssuedSession, SessionError> {
        let now = self.clock.now();
        let token = self.tokens.generate_session_token();
        let csrf_token = self.tokens.generate_csrf_token();
        let absolute_expires_at = now + self.policy().absolute_timeout;

        let session = Session {
            token: token.clone(),
            admin_id,
            role,
            csrf_token: csrf_token.clone(),
            created_at: now,
            absolute_expires_at,
            last_seen_at: now,
        };
        self.sessions.insert(&session).await.map_err(internal)?;

        Ok(IssuedSession {
            token,
            csrf_token,
            absolute_expires_at,
        })
    }

    /// Authenticate an inbound session token: reject an unknown or expired
    /// session, else slide the idle window forward and return the session's
    /// identity for the delivery layer to act on.
    pub async fn authenticate(
        &self,
        token: &SessionToken,
    ) -> Result<AuthenticatedSession, SessionError> {
        let who = self.identify(token).await?;
        let now = self.clock.now();
        self.sessions.touch(token, now).await.map_err(internal)?;
        Ok(who)
    }

    /// The live session of `token` and when it was judged; an expired one
    /// is removed (best effort; the verdict stands).
    async fn live(&self, token: &SessionToken) -> Result<(Session, SystemTime), SessionError> {
        let now = self.clock.now();
        let session = self
            .sessions
            .find(token)
            .await
            .map_err(internal)?
            .ok_or(SessionError::NotFound)?;
        if self.policy().is_expired(&session, now) {
            let _ = self.sessions.delete(token).await;
            return Err(SessionError::Expired);
        }
        Ok((session, now))
    }

    /// Who the session of `token` is, WITHOUT sliding its idle window (the
    /// notifications' stream, decision 0113, must not keep it alive).
    pub async fn identify(
        &self,
        token: &SessionToken,
    ) -> Result<AuthenticatedSession, SessionError> {
        let (session, _) = self.live(token).await?;
        Ok(AuthenticatedSession {
            admin_id: session.admin_id,
            role: session.role,
            csrf_token: session.csrf_token,
            signed_in_at: session.created_at,
        })
    }

    /// Where the session of `token` stands, WITHOUT sliding its idle window:
    /// the shell asks this when the person comes back to the tab, so asking
    /// must not keep alive a session nobody used. An expired session is
    /// removed, as [`Self::authenticate`] does.
    pub async fn status(&self, token: &SessionToken) -> Result<SessionStatus, SessionError> {
        let (session, now) = self.live(token).await?;
        let policy = self.policy();
        Ok(SessionStatus {
            idle_expires_at: policy.idle_deadline(&session),
            absolute_expires_at: session.absolute_expires_at,
            idle_timeout: policy.idle_timeout,
            now,
        })
    }

    /// Verify a mutating request's CSRF header against the authenticated
    /// session. Call this for every state-changing request, after
    /// [`Self::authenticate`] has confirmed the session itself is live.
    pub fn verify_csrf(
        &self,
        session: &AuthenticatedSession,
        header_value: Option<&str>,
    ) -> Result<(), SessionError> {
        match header_value {
            Some(candidate) if session.csrf_token.verify(candidate) => Ok(()),
            _ => Err(SessionError::CsrfMismatch),
        }
    }

    /// Rotate a session: issue a fresh token/CSRF pair for the same admin and
    /// revoke the old one, without requiring a fresh login.
    ///
    /// Callers invoke this whenever a session's privilege level changes (for
    /// example, a future step-up to a higher role) so that a token captured
    /// before the change cannot ride along after it.
    pub async fn rotate(&self, old_token: &SessionToken) -> Result<IssuedSession, SessionError> {
        let authenticated = self.authenticate(old_token).await?;
        self.sessions.delete(old_token).await.map_err(internal)?;
        self.issue(authenticated.admin_id, authenticated.role).await
    }

    /// Revoke a session server-side (logout). Idempotent: revoking a token
    /// that is already gone is not an error.
    pub async fn revoke(&self, token: &SessionToken) -> Result<(), SessionError> {
        self.sessions.delete(token).await.map_err(internal)
    }

    /// Whether `admin` has a session alive now, under today's policy: what a
    /// module's credentials made from their sign-in (the lake console's)
    /// last for.
    pub async fn signed_in(&self, admin: &AdminId) -> Result<bool, SessionError> {
        let now = self.clock.now();
        let policy = self.policy();
        let sessions = self.sessions.of_admin(admin).await.map_err(internal)?;
        Ok(sessions.iter().any(|s| !policy.is_expired(s, now)))
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
