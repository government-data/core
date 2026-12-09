//! HTTP boundary for administrator login.
//!
//! Translates `POST /auth/login` into a call on the application
//! [`LoginService`] and maps the outcome back to a status code. It holds no
//! business logic: every security decision (constant-time verification,
//! lockout) lives in the application and domain layers; this module only speaks
//! HTTP.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::SystemTime;

use crate::{AuditService, SessionService};
use crate::{LoginError, LoginRequest, LoginService};
use axum::extract::{ConnectInfo, FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use domain::{AuditEventType, Email, NewAuditEvent};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use http_kit::error::{ApiError, ErrorResponse};

use crate::http::session::attach_session_cookies;
use http_kit::rate_limit::{RateLimiter, SignInLimits};

/// State for the login route: the credential check, the session issuer a
/// successful login hands off to, the audit trail, and the app-level rate
/// limiters guarding the route independently of Traefik's edge-wide limit.
#[derive(Clone)]
pub struct LoginState {
    login: LoginService,
    sessions: SessionService,
    audit: AuditService,
    /// Every attempt from one client address (an office's NAT is one).
    per_ip: Arc<RateLimiter>,
    /// Every attempt at one e-mail.
    per_account: Arc<RateLimiter>,
}

impl std::fmt::Debug for LoginState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginState").finish_non_exhaustive()
    }
}

/// Mount the auth routes with the login, session, and audit services as
/// their state.
///
/// `limits` caps login attempts per client IP (`per_ip`, sized for an office
/// behind one NAT) *and*, independently, per submitted account email
/// (`per_account`) — Traefik's edge limit sees neither the parsed body nor
/// per-route semantics, so per-account limiting has to live here.
pub fn routes(
    login: LoginService,
    sessions: SessionService,
    audit: AuditService,
    limits: impl Into<SignInLimits>,
) -> Router {
    let limits = limits.into();
    Router::new()
        .route("/auth/login", post(login_handler))
        .route(
            "/auth/captcha",
            axum::routing::get(crate::http::captcha::captcha_handler),
        )
        .with_state(LoginState {
            login,
            sessions,
            audit,
            per_ip: Arc::new(RateLimiter::new(limits.per_ip)),
            per_account: Arc::new(RateLimiter::new(limits.per_account)),
        })
}

/// The JSON body of a login request.
#[derive(Debug, Deserialize, ToSchema)]
pub struct LoginBody {
    /// The administrator's email address.
    #[schema(example = "admin@example.com")]
    email: String,
    /// The administrator's password.
    password: String,
    /// The Turnstile token, when the API asked for it (`captcha_required`).
    #[serde(default)]
    captcha: Option<String>,
}

/// The success body: the authenticated administrator's id.
#[derive(Debug, Serialize, ToSchema)]
pub struct LoginOk {
    /// The authenticated administrator's opaque id.
    admin_id: String,
}

/// The client's IP address, resolved from proxy headers or the socket.
///
/// Behind Traefik the real client address arrives in `X-Forwarded-For` (the
/// first, client-most hop) or `X-Real-IP`; direct connections fall back to the
/// peer socket recorded in [`ConnectInfo`]. This is the identity the application
/// throttles per-IP, so getting it from the forwarded header — not the proxy's
/// own socket — is what makes IP lockout meaningful in production.
///
/// `pub(crate)` so [`crate::http::session`]'s logout handler can reuse the same
/// resolution logic for its own audit-event IP, rather than duplicating it.
#[derive(Debug)]
pub struct ClientIp(pub String);

impl<S> FromRequestParts<S> for ClientIp
where
    S: Send + Sync,
{
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        if let Some(ip) = forwarded_ip(parts) {
            return Ok(Self(ip));
        }
        // `ConnectInfo` is present in the request extensions only when the server
        // is served with `into_make_service_with_connect_info`; absent that, we
        // degrade to a stable sentinel rather than failing the request.
        if let Some(ConnectInfo(addr)) = parts.extensions.get::<ConnectInfo<SocketAddr>>() {
            return Ok(Self(addr.ip().to_string()));
        }
        Ok(Self("unknown".to_string()))
    }
}

/// Extract the client-most IP from `X-Forwarded-For`, else `X-Real-IP`.
fn forwarded_ip(parts: &Parts) -> Option<String> {
    let headers = &parts.headers;
    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        if let Some(first) = xff.split(',').next() {
            let ip = first.trim();
            if !ip.is_empty() {
                return Some(ip.to_string());
            }
        }
    }
    headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Handle `POST /auth/login`.
///
/// `200` with the admin id and fresh session/CSRF cookies on success; `401`
/// for invalid credentials (identical for a wrong password and a nonexistent
/// account); `429` with `Retry-After` when the IP or account has hit the
/// app-level rate limit, or when the account/IP is locked out (see
/// [`LoginError::TooManyAttempts`] — a distinct mechanism from the rate limit:
/// lockout counts *failures*, the rate limit counts *every* attempt); `503`
/// when the directory (LDAP / AD) does not answer; `500` on an internal
/// failure. Every successful login issues a brand-new session —
/// there is no "reuse the prior session" path — which is what satisfies
/// session rotation on login.
#[utoipa::path(
    post,
    path = "/auth/login",
    request_body = LoginBody,
    responses(
        (status = 200, description = "Signed in; sets session and csrf cookies", body = LoginOk),
        (status = 401, description = "Invalid credentials (wrong password or unknown account)", body = ErrorResponse),
        (status = 422, description = "Malformed request (per-field validation)", body = ErrorResponse),
        (status = 429, description = "Rate-limited or locked out; carries Retry-After", body = ErrorResponse),
        (status = 500, description = "Internal error", body = ErrorResponse),
        (status = 403, description = "The directory accepted the password but does not let the account in: `directory_account_disabled`, `directory_account_expired`, `directory_password_change`, `directory_account_restricted` or `directory_no_access`", body = ErrorResponse),
        (status = 503, description = "The directory (LDAP / AD) is not responding", body = ErrorResponse),
    ),
    tag = "auth",
)]
#[allow(clippy::too_many_lines)] // TODO(0034): split
pub async fn login_handler(
    State(state): State<LoginState>,
    captcha: Option<axum::Extension<crate::http::captcha::Captcha>>,
    ClientIp(client_ip): ClientIp,
    headers: HeaderMap,
    jar: CookieJar,
    Json(body): Json<LoginBody>,
) -> Response {
    // Validate the request shape first (AC: validation errors are 422 with
    // per-field detail). A malformed email or empty password is a request
    // problem, distinct from — and revealing nothing about — whether any account
    // exists, so surfacing the field is safe.
    let mut invalid = BTreeMap::new();
    if Email::parse(body.email.trim()).is_err() {
        invalid.insert(
            "email".to_string(),
            "must be a valid email address".to_string(),
        );
    }
    if body.password.is_empty() {
        invalid.insert("password".to_string(), "must not be empty".to_string());
    }
    if !invalid.is_empty() {
        return ApiError::validation(invalid).into_response();
    }

    let now = SystemTime::now();
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let email_attempted = body.email.trim().to_ascii_lowercase();

    // Rate-limit by IP and by the submitted account independently, so an
    // attacker spraying many accounts from one IP is capped by the IP key,
    // and one hammering a single account from many IPs is capped by the
    // account key. Checked before any credential work — a rejected request
    // costs no argon2 verification and touches no lockout counters, and is
    // not itself an audited auth event (it never reached one).
    let checks = [
        (&state.per_ip, format!("ip:{client_ip}")),
        (&state.per_account, format!("acct:{email_attempted}")),
    ];
    for (limiter, key) in checks {
        if let Err(exceeded) = limiter.check(&key, now) {
            tracing::warn!(
                key,
                retry_after_secs = exceeded.retry_after.as_secs(),
                "login rate limit exceeded"
            );
            let mut response = too_many_attempts().into_response();
            if let Ok(value) = HeaderValue::from_str(&exceeded.retry_after.as_secs().to_string()) {
                response.headers_mut().insert(header::RETRY_AFTER, value);
            }
            return response;
        }
    }

    // After several failures from this IP, the captcha (if there is one).
    let captcha = captcha.map(|axum::Extension(c)| c);
    if let Some(c) = &captcha {
        if c.required_for_login(&client_ip) {
            if let Err(e) = c.verify(body.captcha.as_deref(), &client_ip).await {
                return e.into_response();
            }
        }
    }

    let request = LoginRequest {
        email: body.email,
        password: body.password,
        client_ip: client_ip.clone(),
    };

    // Best-effort: an outage in the audit store must never block a real
    // login, so a `record` failure only logs — it does not change the
    // response.
    let audit = |event_type: AuditEventType, admin_id: Option<domain::AdminId>| {
        state.audit.record(NewAuditEvent {
            event_type,
            admin_id,
            email_attempted: Some(email_attempted.clone()),
            ip: client_ip.clone(),
            user_agent: user_agent.clone(),
            occurred_at: now,
        })
    };

    match state.login.login(request).await {
        Ok(authenticated) => {
            if let Some(c) = &captcha {
                c.record_success(&client_ip);
            }
            let id = authenticated.id;
            if let Err(e) = audit(AuditEventType::LoginSucceeded, Some(id.clone())).await {
                tracing::warn!("login: failed to record audit event: {e}");
            }
            match state.sessions.start(id.clone(), authenticated.role).await {
                Ok(issued) => {
                    let jar = attach_session_cookies(jar, &issued);
                    (
                        StatusCode::OK,
                        jar,
                        Json(LoginOk {
                            admin_id: id.as_str().to_string(),
                        }),
                    )
                        .into_response()
                }
                Err(e) => ApiError::internal(format!("login: failed to issue session: {e}"))
                    .into_response(),
            }
        }
        Err(LoginError::InvalidCredentials) => {
            if let Some(c) = &captcha {
                c.record_failure(&client_ip);
            }
            if let Err(e) = audit(AuditEventType::LoginFailed, None).await {
                tracing::warn!("login: failed to record audit event: {e}");
            }
            // Coarse on purpose: identical for a wrong password and an unknown
            // account, so the response never reveals whether the email exists.
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "invalid_credentials",
                "Invalid email or password.",
            )
            .into_response()
        }
        Err(LoginError::TooManyAttempts { retry_after_secs }) => {
            if let Err(e) = audit(AuditEventType::LockedOut, None).await {
                tracing::warn!("login: failed to record audit event: {e}");
            }
            let mut response = too_many_attempts().into_response();
            if let Some(secs) = retry_after_secs {
                if let Ok(value) = HeaderValue::from_str(&secs.to_string()) {
                    response.headers_mut().insert(header::RETRY_AFTER, value);
                }
            }
            response
        }
        // The directory accepted the password but not the person: say why, so
        // they know whom to ask (IT for the account, an administrator here
        // for access). Not a failed attempt.
        Err(LoginError::DirectoryRefused(why)) => {
            if let Err(e) = audit(AuditEventType::LoginFailed, None).await {
                tracing::warn!("login: failed to record audit event: {e}");
            }
            ApiError::new(
                StatusCode::FORBIDDEN,
                why.code(),
                "The directory does not let this account sign in here.",
            )
            .into_response()
        }
        // The directory did not answer: the person can do nothing but wait, so
        // say so instead of a generic 500. The cause stays in the log.
        Err(LoginError::DirectoryUnavailable(msg)) => ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "directory_unavailable",
            "The directory is not responding. Please try again later.",
        )
        .with_internal(format!("login: directory unavailable: {msg}"))
        .into_response(),
        // Details are logged server-side; the client only learns it was our fault.
        Err(LoginError::Internal(msg)) => {
            ApiError::internal(format!("login: internal error: {msg}")).into_response()
        }
    }
}

/// The `429` returned both by the pre-check rate limiter and by a lockout. The
/// caller attaches the `Retry-After` header, since its value differs per source.
fn too_many_attempts() -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "too_many_attempts",
        "Too many attempts. Please try again later.",
    )
}
