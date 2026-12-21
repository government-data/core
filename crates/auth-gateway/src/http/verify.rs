//! The gate Traefik asks before serving an application that does not speak
//! OAuth (forwardAuth): `GET /auth/verify` answers `204` with the person's
//! identity in `X-Auth-*` headers, which Traefik hands to the application
//! (`authResponseHeaders`); without a session, a page goes to sign in and
//! comes back, anything else gets `401`. `?role=admin` also requires that
//! role (`403` otherwise).
//!
//! It is also the gate of the modules with `auth: forward` (the user guide
//! at `/docs`), as the core's `module-forward-auth` middleware (quality-sdk
//! decision 0002).
//!
//! A service account's token (`Authorization: Bearer <access key>.<secret>`,
//! ADR 0016) passes it too (quality decision 0114, point 4: an entity's ETL
//! lands files): the module gets the owner in `X-Auth-User`/`-Email`/`-Role`
//! and the service account in `X-Auth-Service-Account`, and asks
//! `/v1/iam/effective?subject=<owner>&service_account=<id>` what both allow.
//! A bearer of another shape (a module's own token) is not ours: the gate
//! looks at the cookie as before. A token never goes to sign in, never passes
//! `?role=`, and its uses are limited per access key (`429`). Not logged.

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use axum_extra::extract::cookie::CookieJar;
use domain::Role;
use serde::Deserialize;

use crate::http::session::{service_token_limited, SESSION_COOKIE};
use crate::{AdminRepository, AuthenticatedSession, SessionError, SessionService, SessionToken};

/// The account's id.
pub const AUTH_USER_HEADER: &str = "x-auth-user";
/// The account's email.
pub const AUTH_EMAIL_HEADER: &str = "x-auth-email";
/// The session's role.
pub const AUTH_ROLE_HEADER: &str = "x-auth-role";
/// The service account whose token came, acting for the account in
/// [`AUTH_USER_HEADER`]; empty for a person's session.
pub const AUTH_SERVICE_ACCOUNT_HEADER: &str = "x-auth-service-account";

#[derive(Clone)]
pub struct VerifyState {
    sessions: SessionService,
    admins: Arc<dyn AdminRepository>,
}

impl std::fmt::Debug for VerifyState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerifyState").finish_non_exhaustive()
    }
}

/// Mount `/auth/verify`. It goes without
/// [`crate::http::session::require_session`], which would answer `401`
/// instead of sending a page to sign in.
pub fn routes(sessions: SessionService, admins: Arc<dyn AdminRepository>) -> Router {
    Router::new()
        .route("/auth/verify", get(verify_handler))
        .with_state(VerifyState { sessions, admins })
}

#[derive(Debug, Deserialize)]
pub struct VerifyQuery {
    /// A role the session must have, exactly (as `require_role`).
    role: Option<String>,
}

async fn verify_handler(
    State(state): State<VerifyState>,
    Query(q): Query<VerifyQuery>,
    jar: CookieJar,
    headers: HeaderMap,
) -> Response {
    let role = match q.role.as_deref().map(Role::parse) {
        None => None,
        Some(Ok(role)) => Some(role),
        // A typo in the middleware's address must not open the gate.
        Some(Err(_)) => return no_store(StatusCode::FORBIDDEN.into_response()),
    };
    if let Some(token) = service_token(&headers) {
        return match state.sessions.authenticate_service(token).await {
            // A token acts for a person within its own policies: never as a
            // role (the routes that ask one are people's).
            Ok(Some(_)) if role.is_some() => no_store(StatusCode::FORBIDDEN.into_response()),
            Ok(Some(p)) => {
                let who = Who {
                    admin_id: p.owner_id.as_str(),
                    role: p.owner_role.as_str(),
                    service_account: &p.service_account_id,
                };
                identity(&state, who).await
            }
            Ok(None) => no_store(StatusCode::UNAUTHORIZED.into_response()),
            Err(SessionError::RateLimited(after)) => no_store(service_token_limited(after)),
            Err(e) => {
                tracing::warn!("verify: service token check failed: {e}");
                no_store(StatusCode::UNAUTHORIZED.into_response())
            }
        };
    }
    match current_session(&state.sessions, &jar).await {
        Some(session) if role.as_ref().is_none_or(|r| *r == session.role) => {
            identity(&state, Who::session(&session)).await
        }
        Some(_) => no_store(StatusCode::FORBIDDEN.into_response()),
        None if wants_page(&headers) => {
            redirect(&headers, &sign_in_then_back(forwarded_uri(&headers)))
        }
        None => no_store(StatusCode::UNAUTHORIZED.into_response()),
    }
}

/// A service account's token in `Authorization: Bearer`, if the header holds
/// one of that shape; any other bearer is a module's own business.
fn service_token(headers: &HeaderMap) -> Option<&str> {
    let token = headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")?
        .trim();
    crate::domain::parse_service_token(token).map(|_| token)
}

/// Who passes the gate: an account, and the service account acting for it.
struct Who<'a> {
    admin_id: &'a str,
    role: &'a str,
    service_account: &'a str,
}

impl<'a> Who<'a> {
    fn session(session: &'a AuthenticatedSession) -> Self {
        Self {
            admin_id: session.admin_id.as_str(),
            role: session.role.as_str(),
            service_account: "",
        }
    }
}

/// `204` with who the session is. Every header goes, empty when there is no
/// value: Traefik replaces only the headers the gate sends, so a missing one
/// would let the client's own `X-Auth-*` through to the application.
async fn identity(state: &VerifyState, who: Who<'_>) -> Response {
    let email = match state
        .admins
        .find_by_id(&domain::AdminId::new(who.admin_id))
        .await
    {
        Ok(Some(account)) => account.email.to_string(),
        _ => String::new(),
    };
    let mut response = no_store(StatusCode::NO_CONTENT.into_response());
    let h = response.headers_mut();
    for (name, value) in [
        (AUTH_USER_HEADER, who.admin_id),
        (AUTH_EMAIL_HEADER, email.as_str()),
        (AUTH_ROLE_HEADER, who.role),
        (AUTH_SERVICE_ACCOUNT_HEADER, who.service_account),
    ] {
        h.insert(
            name,
            HeaderValue::from_str(value).unwrap_or(HeaderValue::from_static("")),
        );
    }
    response
}

async fn current_session(
    sessions: &SessionService,
    jar: &CookieJar,
) -> Option<AuthenticatedSession> {
    let cookie = jar.get(SESSION_COOKIE)?;
    sessions
        .authenticate(&SessionToken::from_raw(cookie.value()))
        .await
        .ok()
}

/// The request Traefik asks about (`X-Forwarded-Uri`).
fn forwarded_uri(headers: &HeaderMap) -> Option<&str> {
    headers.get("x-forwarded-uri").and_then(|v| v.to_str().ok())
}

/// Whether the request is a page a person is opening — then signing in makes
/// sense; a script's request gets `401` instead of a login page in its body.
fn wants_page(headers: &HeaderMap) -> bool {
    let method = headers
        .get("x-forwarded-method")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("GET");
    let html = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("text/html"));
    matches!(method, "GET" | "HEAD") && html
}

/// The sign-in screen, set to come back to the page asked for. Only a path of
/// this site (`next` must not send anyone elsewhere); `page=1` tells the
/// screen it is not one of its own routes, so it loads it whole.
fn sign_in_then_back(asked: Option<&str>) -> String {
    let back = asked
        .and_then(crate::domain::return_path::local_path)
        .unwrap_or("/");
    format!("/login?next={}&page=1", encode(back))
}

fn encode(path: &str) -> String {
    let mut encoded = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    encoded
}

/// The site the person asked for (`X-Forwarded-Proto` and
/// `X-Forwarded-Host`, from Traefik), as `https://host`. Traefik resolves a
/// relative `Location` against the gate's own address (`http://api:8080`), so
/// the redirect has to name the site; without both headers it stays relative.
fn public_origin(headers: &HeaderMap) -> Option<String> {
    let get = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let proto = get("x-forwarded-proto").filter(|p| matches!(*p, "https" | "http"))?;
    let host = get("x-forwarded-host").filter(|h| {
        !h.is_empty()
            && h.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'))
    })?;
    Some(format!("{proto}://{host}"))
}

fn redirect(headers: &HeaderMap, path: &str) -> Response {
    let to = format!("{}{path}", public_origin(headers).unwrap_or_default());
    match HeaderValue::from_str(&to) {
        Ok(location) => {
            no_store((StatusCode::FOUND, [(header::LOCATION, location)]).into_response())
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_bearer_of_our_shape_is_a_service_token() {
        let ours = format!("CAL{}.{}", "A".repeat(16), "0".repeat(64));
        let with = |v: &str| {
            let mut h = HeaderMap::new();
            h.insert(header::AUTHORIZATION, HeaderValue::from_str(v).unwrap());
            h
        };
        assert_eq!(
            service_token(&with(&format!("Bearer {ours}"))),
            Some(ours.as_str())
        );
        assert_eq!(
            service_token(&with(&format!("Bearer  {ours} "))),
            Some(ours.as_str())
        );
        assert_eq!(service_token(&with("Bearer eyJhbGciOi.eyJzdWIi.sig")), None);
        assert_eq!(service_token(&with(&format!("Basic {ours}"))), None);
        assert_eq!(service_token(&HeaderMap::new()), None);
    }

    #[test]
    fn verify_comes_back_to_a_path_of_this_site_only() {
        assert_eq!(
            sign_in_then_back(Some("/facturacion/?mes=2026-10")),
            "/login?next=/facturacion/%3Fmes%3D2026-10&page=1"
        );
        for outside in [
            None,
            Some("https://other.site/"),
            Some("//other.site/"),
            Some("/\t/other.site/"),
            Some("/\\other.site"),
        ] {
            assert_eq!(
                sign_in_then_back(outside),
                "/login?next=/&page=1",
                "{outside:?}"
            );
        }
    }

    #[test]
    fn the_redirect_names_the_site_traefik_was_asked_for() {
        let mut headers = HeaderMap::new();
        assert_eq!(public_origin(&headers), None);
        headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        assert_eq!(public_origin(&headers), None);
        headers.insert(
            "x-forwarded-host",
            HeaderValue::from_static("quality.example.com"),
        );
        assert_eq!(
            public_origin(&headers).as_deref(),
            Some("https://quality.example.com")
        );
        headers.insert(
            "x-forwarded-host",
            HeaderValue::from_static("localhost:8443"),
        );
        assert_eq!(
            public_origin(&headers).as_deref(),
            Some("https://localhost:8443")
        );
        for odd in ["other.site/x", "a@other.site", "a b", ""] {
            headers.insert("x-forwarded-host", HeaderValue::from_static(odd));
            assert_eq!(public_origin(&headers), None, "{odd:?}");
        }
        headers.insert(
            "x-forwarded-host",
            HeaderValue::from_static("quality.example.com"),
        );
        headers.insert("x-forwarded-proto", HeaderValue::from_static("javascript"));
        assert_eq!(public_origin(&headers), None);
    }

    #[test]
    fn only_a_page_goes_to_sign_in() {
        let mut headers = HeaderMap::new();
        assert!(!wants_page(&headers));
        headers.insert(header::ACCEPT, HeaderValue::from_static("text/html,*/*"));
        assert!(wants_page(&headers));
        headers.insert("x-forwarded-method", HeaderValue::from_static("POST"));
        assert!(!wants_page(&headers));
        headers.insert("x-forwarded-method", HeaderValue::from_static("GET"));
        headers.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
        assert!(!wants_page(&headers));
    }
}
