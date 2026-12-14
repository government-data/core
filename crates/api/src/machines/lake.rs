//! The lake's gate (0066, point 10): the Traefik in front of RustFS, on
//! each lake node, requires the client certificate and asks
//! `GET /internal/machines/lake/check` through `forwardAuth`, on the
//! application's entry point of the gates' own. Two certificates are in a
//! check. The gate's own, which it presents to ask and the application's
//! Traefik writes in the header every machine route reads
//! (`passTLSClientCert`): who asks, which no one can forge. And the one of
//! the machine at the gate's door, which the gate's Traefik names in
//! `X-Forwarded-Tls-Client-Cert-Info`: for whom, believed only because a
//! gate asks. 200 with an empty body lets the request through; anything
//! else is Traefik's answer to it. The original path is not read: the
//! answer is the machine's; the original method (`X-Forwarded-Method`) only
//! while the lake moves into pools (core decision 0110: writes pause at the
//! source's gates for the move's last moment). No session, no CSRF. A pass is not audited, one per
//! request to the lake; a refusal is. Neither the request nor a
//! certificate is logged.
//!
//! One thing more is read of the request: a session token a module made
//! from a person's sign-in with us (the lake console's credentials, in
//! `X-Amz-Security-Token` or a presigned URL's query). Such a request passes
//! only while that person is signed in to the core and still holds the
//! actions behind every value the token carries, for the client the gate
//! names in `X-Qd-People-Client` (its people client, a header the gate
//! writes over whatever came; believed, as the machine's, because a gate
//! asks). Without that name such a token never passes. Answers about a
//! person are kept for 5 seconds.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use application::{LakeCheckError, MachinesService};
use auth_gateway::http::client_cert::{
    certificate_refused, ClientCertificateError, ClientCertificates,
};
use auth_gateway::http::client_cert_info::named_machine;
use auth_gateway::{AuthorizationServer, MachineCertificate, SessionService, SignedInCredential};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Router};
use domain::AdminId;

use super::origin;
use crate::auth::ClientIp;
use crate::error::ApiError;

/// The path, as the API sees it.
pub const CHECK_PATH: &str = "/internal/machines/lake/check";

/// The header in which the gate names its people client.
pub const PEOPLE_CLIENT_HEADER: &str = "x-qd-people-client";

/// How long an answer about a person is kept.
const PERSON_KEPT: Duration = Duration::from_secs(5);

/// Answers about a person by client and credential, with when they were made.
type Kept = Arc<Mutex<HashMap<(String, SignedInCredential), (Instant, bool)>>>;

/// Who the people behind a module's credentials are now: the provider (the
/// client's role claim) and the sessions.
#[derive(Clone)]
pub struct LakePeople {
    provider: AuthorizationServer,
    sessions: SessionService,
    kept: Kept,
}

impl std::fmt::Debug for LakePeople {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LakePeople").finish_non_exhaustive()
    }
}

impl LakePeople {
    pub fn new(provider: AuthorizationServer, sessions: SessionService) -> Self {
        Self {
            provider,
            sessions,
            kept: Arc::default(),
        }
    }

    /// The credential the request carries, if one of a sign-in with us.
    fn credential(&self, headers: &HeaderMap) -> Option<SignedInCredential> {
        let issuer = self.provider.issuer();
        let token = headers
            .get("x-amz-security-token")
            .and_then(|v| v.to_str().ok())
            .map(String::from)
            .or_else(|| presigned_token(headers));
        SignedInCredential::read(&token?, issuer)
    }

    /// Whether `credential` still stands for `client`: signed in, and every
    /// value still given.
    async fn stands(&self, client: &str, credential: &SignedInCredential) -> bool {
        let key = (client.to_string(), credential.clone());
        if let Some((at, answer)) = self.kept.lock().expect("kept").get(&key) {
            if at.elapsed() < PERSON_KEPT {
                return *answer;
            }
        }
        let person = AdminId::new(credential.person.as_str());
        let answer = self.provider.still_gives(client, credential).await
            && self.sessions.signed_in(&person).await.unwrap_or(false);
        let mut kept = self.kept.lock().expect("kept");
        kept.retain(|_, (at, _)| at.elapsed() < PERSON_KEPT);
        kept.insert(key, (Instant::now(), answer));
        answer
    }
}

/// `X-Amz-Security-Token` in a presigned URL's query, as the gate passes the
/// original URI (`X-Forwarded-Uri`).
fn presigned_token(headers: &HeaderMap) -> Option<String> {
    let uri = headers.get("x-forwarded-uri")?.to_str().ok()?;
    let query = uri.split_once('?')?.1;
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(name, _)| name.eq_ignore_ascii_case("x-amz-security-token"))
        .and_then(|(_, value)| percent_decoded(value))
}

/// `%XX` decoded (and `+` as a space); `None` if malformed.
fn percent_decoded(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Mount the route; `certificates` says whether the client certificate
/// header is trusted; `people`, who a module's credentials speak for
/// (without it, no person is checked: no provider, no such credential).
pub fn routes(
    machines: MachinesService,
    certificates: ClientCertificates,
    people: Option<LakePeople>,
) -> Router {
    Router::new()
        .route(CHECK_PATH, get(lake_check_handler))
        .with_state(machines)
        .layer(Extension(certificates))
        .layer(Extension(people))
}

/// `GET /internal/machines/lake/check`: may the machine this gate names
/// reach the lake?
#[utoipa::path(
    get,
    path = "/internal/machines/lake/check",
    responses(
        (status = 200, description = "It may: asked by a gate of the lake (an approved or draining machine of role lake or lake-replica, by its certificate), for an approved or draining machine of any role, named in X-Forwarded-Tls-Client-Cert-Info with its serial in use or next. Kept for 5 seconds"),
        (status = 401, description = "Not asked by a gate, or for no such machine"),
        (status = 403, description = "The request carries a session token made from a person's sign-in with us, and that person is no longer signed in to the core or no longer holds what it carries (for the client in X-Qd-People-Client)"),
        (status = 503, description = "The lake moves into pools (core decision 0110): a write at the source's gates while writes pause (lake_moving), or anything at them once the lake is the pool's (lake_moved); a write not between the lake's machines while a pool leaves (lake_paused); try again"),
        (status = 503, description = "The client certificate header is not trusted"),
    ),
    tag = "machines",
)]
pub async fn lake_check_handler(
    State(machines): State<MachinesService>,
    ClientIp(ip): ClientIp,
    Extension(people): Extension<Option<LakePeople>>,
    headers: HeaderMap,
    asker: Result<MachineCertificate, ClientCertificateError>,
) -> Response {
    let asker = match asker {
        Ok(asker) => asker,
        Err(refused) => return refused.into_response(),
    };
    let (named, origin) = (named_machine(&headers), origin(ip, &headers));
    if let Some(refused) = move_refusal(&machines, &asker, named.as_ref(), &headers).await {
        return refused;
    }
    let checked = machines.check_lake_for(&asker, named.as_ref(), &origin);
    match checked.await {
        Ok(()) => match people {
            Some(people) => person_check(&people, &headers).await,
            None => StatusCode::OK.into_response(),
        },
        Err(LakeCheckError::Refused) => certificate_refused().into_response(),
        Err(LakeCheckError::Backend(e)) => {
            ApiError::internal(format!("lake check: {e}")).into_response()
        }
    }
}

/// While the lake moves into pools (core decision 0110): 503 for a write
/// at the source's gates during the move's last moment, and for anything
/// at them once the lake is the pool's (clients try again and reach the
/// pool once `qd-lake` resolves there); a write not between the lake's
/// own machines while a pool leaves the lake of pools. The original method is read
/// (`X-Forwarded-Method`) for this alone.
async fn move_refusal(
    machines: &MachinesService,
    asker: &MachineCertificate,
    named: Option<&MachineCertificate>,
    headers: &HeaderMap,
) -> Option<Response> {
    let asker = asker.common_name.as_deref()?;
    let named = named.and_then(|n| n.common_name.as_deref()).unwrap_or("");
    let method = headers
        .get("x-forwarded-method")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("GET");
    let why = machines.lake_move_refusal(asker, named, method).await?;
    tracing::debug!(
        asker,
        named,
        method,
        why,
        "lake: refused while the lake moves"
    );
    let retry = [(axum::http::header::RETRY_AFTER, "5")];
    Some((StatusCode::SERVICE_UNAVAILABLE, retry, why).into_response())
}

/// The machine may pass: and the person, if the request speaks for one.
async fn person_check(people: &LakePeople, headers: &HeaderMap) -> Response {
    let Some(credential) = people.credential(headers) else {
        return StatusCode::OK.into_response();
    };
    let client = headers
        .get(PEOPLE_CLIENT_HEADER)
        .and_then(|v| v.to_str().ok())
        .filter(|c| !c.is_empty());
    let stands = match client {
        Some(client) => people.stands(client, &credential).await,
        None => false,
    };
    if stands {
        return StatusCode::OK.into_response();
    }
    tracing::info!(
        person = %credential.person,
        client = client.unwrap_or("-"),
        "lake: a sign-in's credentials refused (signed out, or no longer held)"
    );
    StatusCode::FORBIDDEN.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_presigned_urls_token_is_read_from_the_forwarded_uri() {
        let mut h = HeaderMap::new();
        h.insert(
            "x-forwarded-uri",
            "/qd-lake/k?X-Amz-Algorithm=AWS4&X-Amz-Security-Token=ab%2Ec%3D&x=1"
                .parse()
                .unwrap(),
        );
        assert_eq!(presigned_token(&h).as_deref(), Some("ab.c="));
        h.insert(
            "x-forwarded-uri",
            "/qd-lake/k?X-Amz-Algorithm=AWS4".parse().unwrap(),
        );
        assert_eq!(presigned_token(&h), None);
    }

    #[test]
    fn a_malformed_escape_is_none() {
        assert_eq!(percent_decoded("a%2"), None);
        assert_eq!(percent_decoded("a%zz"), None);
        assert_eq!(percent_decoded("a+b%20c").as_deref(), Some("a b c"));
    }
}
