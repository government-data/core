//! An expired machine recovers its certificate (decision 0099), on the
//! public entry point, as its certificate no longer passes the internal
//! one's handshake:
//!
//! | Route                             | Does                                  |
//! | --------------------------------- | ------------------------------------- |
//! | `GET /install/recover/nonce`      | a nonce, single use, for 60 s         |
//! | `POST /install/recover`           | the old certificate, a new request and the proof → a new certificate |
//!
//! No session and no client certificate: the proof is the old key's
//! signature. Limited per source address and per machine name (the login's
//! limits), and the body to [`JOIN_BODY_LIMIT`] twice over. Every refusal
//! is one 401 that does not say which check failed; the reason is in the
//! audit. Neither the certificate, the request nor the proof is logged.

use std::sync::Arc;
use std::time::SystemTime;

use application::{MachinesService, RecoverError, RecoverRequest, RECOVER_NONCE_TTL};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use http_kit::rate_limit::{RateLimitConfig, RateLimiter};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::join::{too_many, JOIN_BODY_LIMIT};
use super::renew::RenewOut;
use super::{no_ca, origin};
use crate::auth::ClientIp;
use crate::error::ApiError;

/// The recovery's routes' state: the use cases and the limits.
#[derive(Debug, Clone)]
pub struct RecoverState {
    machines: MachinesService,
    rate_limit: Arc<RateLimiter>,
}

/// Mount the recovery's routes; `rate_limit` applies per source address
/// and per machine name.
pub fn routes(machines: MachinesService, rate_limit: RateLimitConfig) -> Router {
    Router::new()
        .route("/install/recover/nonce", get(nonce_handler))
        .route("/install/recover", post(recover_handler))
        .with_state(RecoverState {
            machines,
            rate_limit: Arc::new(RateLimiter::new(rate_limit)),
        })
        .layer(DefaultBodyLimit::max(JOIN_BODY_LIMIT * 2))
}

/// A nonce to sign.
#[derive(Debug, Serialize, ToSchema)]
pub struct NonceOut {
    nonce: String,
    /// How long it can be used, in seconds.
    expires_in: u64,
}

/// An expired machine asks for a new certificate.
#[derive(Deserialize, ToSchema)]
pub struct RecoverIn {
    /// Its last certificate, PEM, expired.
    certificate: String,
    /// The PKCS#10 signing request of a new EC P-256 key, PEM. Only its key
    /// is used.
    csr: String,
    /// A nonce from `GET /install/recover/nonce`.
    nonce: String,
    /// Base64 of the old key's ECDSA P-256 SHA-256 signature (ASN.1 DER)
    /// over `qd-recover-v1\n<nonce>\n<SHA-256 hex of csr as sent>\n<name>`.
    proof: String,
}

impl std::fmt::Debug for RecoverIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecoverIn").finish_non_exhaustive()
    }
}

/// `GET /install/recover/nonce`: a nonce for one recovery.
#[utoipa::path(
    get,
    path = "/install/recover/nonce",
    responses(
        (status = 200, description = "A nonce, for 60 seconds", body = NonceOut),
        (status = 429, description = "Too many attempts from this address, or nonces outstanding"),
        (status = 503, description = "The installation has no CA"),
    ),
    tag = "machines",
)]
pub async fn nonce_handler(State(state): State<RecoverState>, ClientIp(ip): ClientIp) -> Response {
    if let Some(response) = limited(&state, &format!("recover-nonce:{ip}")) {
        return response;
    }
    match state.machines.recover_nonce() {
        Ok(nonce) => Json(NonceOut {
            nonce,
            expires_in: RECOVER_NONCE_TTL.as_secs(),
        })
        .into_response(),
        Err(e) => error(e),
    }
}

/// `POST /install/recover`: an expired machine's new certificate.
#[utoipa::path(
    post,
    path = "/install/recover",
    request_body = RecoverIn,
    responses(
        (status = 200, description = "Its new certificate", body = RenewOut),
        (status = 401, description = "Refused: one answer for every check"),
        (status = 413, description = "The body is too large"),
        (status = 429, description = "Too many attempts from this address or for this machine"),
        (status = 503, description = "The installation has no CA"),
    ),
    tag = "machines",
)]
pub async fn recover_handler(
    State(state): State<RecoverState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(body): Json<RecoverIn>,
) -> Response {
    if let Some(response) = limited(&state, &format!("recover:{ip}")) {
        return response;
    }
    if let Some(name) = state.machines.recovering_name(&body.certificate) {
        if let Some(response) = limited(&state, &format!("recover-name:{name}")) {
            return response;
        }
    }
    let request = RecoverRequest {
        certificate: body.certificate,
        csr: body.csr,
        nonce: body.nonce,
        proof: body.proof,
    };
    match state
        .machines
        .recover(&request, &origin(ip, &headers))
        .await
    {
        Ok(r) => Json(RenewOut::from(r)).into_response(),
        Err(e) => error(e),
    }
}

/// The 429 to answer when `key` went over its limit.
fn limited(state: &RecoverState, key: &str) -> Option<Response> {
    let exceeded = state.rate_limit.check(key, SystemTime::now()).err()?;
    tracing::warn!(key, "recovery rate limit exceeded");
    Some(too_many(exceeded.retry_after.as_secs()))
}

fn error(e: RecoverError) -> Response {
    match e {
        RecoverError::Refused => ApiError::new(
            StatusCode::UNAUTHORIZED,
            "recover_refused",
            texts::tr!("api.machines.recoverRefused"),
        )
        .into_response(),
        RecoverError::Busy => too_many(RECOVER_NONCE_TTL.as_secs()),
        RecoverError::Unavailable => no_ca(),
        RecoverError::Backend(e) => ApiError::internal(format!("recover: {e}")).into_response(),
    }
}
