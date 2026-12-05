//! A module's jobs' Trino tokens (decision 0090, point 7.1, ruling 60;
//! decision 0107): `POST /v1/tokens/trino` gives a token whose subject is
//! a job's Trino user (`qd-job-<kind>-…`), or `qd-admin` for gold's
//! install, signed ES256 as the installation's own machine client
//! [`OWN_CLIENT`] (audience `trino`, no usable secret: the API signs its
//! tokens itself), `act` the job runner the module names. Only a module's
//! machine client that consumes `sql-query` asks for them.
//!
//! Body: `{job, user, dataset, actor}`; answer `{access_token, expires_in}`.

use api::platform_v1::{require_module_client, ModuleCaller};
use auth_gateway::{AuthorizationServer, JobSubject, JobUserKind};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Extension, Json, Router};
use infrastructure::PgPool;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::OnceCell;

/// The own machine client that signs jobs' Trino tokens.
pub(crate) const OWN_CLIENT: &str = "qd-api-jobs";

/// What a module consumes to ask for its jobs' tokens.
const SQL_QUERY: &str = "sql-query";

#[derive(Clone)]
struct Tokens {
    provider: AuthorizationServer,
    pool: PgPool,
    registered: std::sync::Arc<OnceCell<()>>,
}

/// The route; none without the provider.
pub(crate) fn routes(provider: Option<AuthorizationServer>, pool: &PgPool) -> Router {
    let Some(p) = provider.clone() else {
        return Router::new();
    };
    let state = Tokens {
        provider: p,
        pool: pool.clone(),
        registered: std::sync::Arc::default(),
    };
    Router::new()
        .route("/v1/tokens/trino", post(issue))
        .with_state(state)
        .layer(axum::middleware::from_fn_with_state(
            provider,
            require_module_client,
        ))
}

#[derive(Deserialize)]
struct Ask {
    job: String,
    /// `rules`, `report`, …, or `admin`.
    user: String,
    #[serde(default)]
    dataset: String,
    /// The job runner the token acts for.
    actor: String,
}

fn refused(status: StatusCode, why: &str) -> Response {
    (status, Json(json!({ "error": why }))).into_response()
}

async fn issue(
    State(t): State<Tokens>,
    Extension(caller): Extension<ModuleCaller>,
    Json(ask): Json<Ask>,
) -> Response {
    let consumes = t.provider.client_consumes(&caller.client).await;
    if !consumes.iter().any(|c| c == SQL_QUERY) {
        return refused(
            StatusCode::FORBIDDEN,
            "the module does not consume sql-query",
        );
    }
    let registered = t
        .registered
        .get_or_try_init(|| async {
            let done = infrastructure::oidc::ensure_own_client(
                &t.pool,
                OWN_CLIENT,
                "Jobs on Trino",
                "trino",
                auth_gateway::SigningAlg::ES256,
            )
            .await?;
            if done != infrastructure::oidc::OwnClient::Kept {
                tracing::info!(client = OWN_CLIENT, ?done, "the jobs' Trino client");
            }
            Ok::<(), String>(())
        })
        .await;
    if let Err(e) = registered {
        tracing::error!("v1 tokens/trino: the own client: {e}");
        return refused(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
    }
    let token = if ask.user == "admin" {
        t.provider.trino_admin_token(OWN_CLIENT, &ask.actor).await
    } else {
        let Some(kind) = JobUserKind::parse(&ask.user) else {
            return refused(StatusCode::UNPROCESSABLE_ENTITY, "not a job's Trino user");
        };
        let Ok(subject) = JobSubject::new(&ask.job, kind, &ask.dataset) else {
            return refused(StatusCode::UNPROCESSABLE_ENTITY, "not a job's Trino user");
        };
        t.provider
            .trino_job_token(OWN_CLIENT, &subject, &ask.actor)
            .await
    };
    match token {
        Ok(token) => Json(json!({
            "access_token": token.access_token,
            "expires_in": token.expires_in,
        }))
        .into_response(),
        Err(e) => {
            tracing::error!("v1 tokens/trino: {e:?}");
            refused(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
        }
    }
}

#[cfg(test)]
#[path = "trino_tokens_tests.rs"]
mod tests;
