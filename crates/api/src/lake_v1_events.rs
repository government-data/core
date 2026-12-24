//! A files source's events (quality decision 0114, amendment of
//! 2026-12-24): a module that reads a data bucket's prefix is told by the
//! lake, as soon as an object lands or is removed there, through its own
//! internal route. The core holds the lake's admin adapter, so a module
//! asks it here, with its machine client:
//!
//! | Call | Does |
//! | ---- | ---- |
//! | `PUT /v1/lake/file-events` `{path, token}` | the lake's webhook target made (again): it posts to `https://<INTERNAL_DOMAIN>/modules/<module><path>` with the lake machine's certificate and `Authorization: Bearer <token>`; answers `{arn, status}` |
//! | `PUT /v1/lake/file-events/buckets/{bucket}` `{prefixes}` | the module's rules on the bucket, one per prefix (objects created and removed); every prefix must be under one of the module's claims on that data bucket (`403 not_claimed`); none takes its rules off; answers `{owner, prefixes}` |
//!
//! The token is the module's, never logged; the rules carry the module's
//! name. Without a lake or its adapter every call is a `503`.

use std::sync::Arc;

use application::lake::{LakeAdmins, LakeError};
use auth_gateway::AuthorizationServer;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::put;
use axum::{Extension, Json, Router};
use contracts::lake_admin::{BucketEvents, EventsTarget};
use serde_json::json;

use crate::platform_v1::{require_module_client, ModuleCaller};
use crate::updater_v1::refusal;

#[derive(Clone)]
struct EventsState {
    provider: Option<AuthorizationServer>,
    admins: Option<Arc<dyn LakeAdmins>>,
    data: Option<Arc<dyn auth_gateway::LakeDataBuckets>>,
    /// `https://<INTERNAL_DOMAIN>`.
    internal: String,
}

/// Mount the routes: `admins`, the lake's adapters (none without a lake);
/// `data`, the data buckets and the claims; `internal`, the master's
/// internal name (`INTERNAL_DOMAIN`).
pub fn routes(
    provider: Option<AuthorizationServer>,
    admins: Option<Arc<dyn LakeAdmins>>,
    data: Option<Arc<dyn auth_gateway::LakeDataBuckets>>,
    internal: &str,
) -> Router {
    let state = EventsState {
        provider: provider.clone(),
        admins,
        data,
        internal: format!("https://{}", internal.trim().trim_end_matches('/')),
    };
    Router::new()
        .route("/v1/lake/file-events", put(target))
        .route("/v1/lake/file-events/buckets/{bucket}", put(bucket))
        .with_state(state)
        .layer(axum::middleware::from_fn_with_state(
            provider,
            require_module_client,
        ))
}

/// The module's webhook path: under `/internal/`, plain characters.
fn valid_path(path: &str) -> bool {
    path.starts_with("/internal/")
        && path.len() <= 200
        && !path.contains("..")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.'))
}

async fn module_of(s: &EventsState, caller: &ModuleCaller) -> Result<String, Box<Response>> {
    let Some(provider) = &s.provider else {
        return Err(Box::new(crate::updater_v1::unavailable()));
    };
    provider.client_module(&caller.client).await.ok_or_else(|| {
        Box::new(refusal(
            StatusCode::FORBIDDEN,
            texts::tr!("api.platform.notAModule"),
        ))
    })
}

fn admin(s: &EventsState) -> Result<Arc<dyn application::lake::LakeAdmin>, Box<Response>> {
    s.admins
        .as_ref()
        .map(|a| a.for_lake(&auth_gateway::Lake::main(), ""))
        .ok_or_else(|| {
            Box::new(refusal(
                StatusCode::SERVICE_UNAVAILABLE,
                "the installation has no lake",
            ))
        })
}

fn failed(what: &str, e: LakeError) -> Response {
    match e {
        LakeError::Invalid(why) => refusal(StatusCode::UNPROCESSABLE_ENTITY, why),
        other => {
            tracing::warn!("v1 lake file events {what}: {other:?}");
            refusal(StatusCode::SERVICE_UNAVAILABLE, "the lake did not answer")
        }
    }
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TargetIn {
    path: String,
    token: String,
}

/// The lake's webhook target to the calling module.
async fn target(
    State(s): State<EventsState>,
    Extension(caller): Extension<ModuleCaller>,
    Json(asked): Json<TargetIn>,
) -> Response {
    let module = match module_of(&s, &caller).await {
        Ok(m) => m,
        Err(r) => return *r,
    };
    if !valid_path(&asked.path) || asked.token.len() < 16 || asked.token.len() > 256 {
        return refusal(
            StatusCode::UNPROCESSABLE_ENTITY,
            "a path under /internal/ and a token of 16 to 256 characters",
        );
    }
    let admin = match admin(&s) {
        Ok(a) => a,
        Err(r) => return *r,
    };
    let endpoint = format!("{}/modules/{module}{}", s.internal, asked.path);
    let wanted = EventsTarget {
        endpoint: endpoint.clone(),
        token: asked.token,
    };
    match admin.file_events_target(&wanted).await {
        Ok(state) => {
            tracing::info!(
                module,
                endpoint,
                status = state.status,
                "v1 lake: the file events' target is made"
            );
            Json(json!({ "arn": state.arn, "status": state.status })).into_response()
        }
        Err(e) => failed("target", e),
    }
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct BucketIn {
    #[serde(default)]
    prefixes: Vec<String>,
}

/// The calling module's event rules on a data bucket.
async fn bucket(
    State(s): State<EventsState>,
    Extension(caller): Extension<ModuleCaller>,
    Path(bucket): Path<String>,
    Json(asked): Json<BucketIn>,
) -> Response {
    let module = match module_of(&s, &caller).await {
        Ok(m) => m,
        Err(r) => return *r,
    };
    let Some(data) = &s.data else {
        return refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            "the installation keeps no data buckets",
        );
    };
    let owner_ok = contracts::lake_admin::valid_events_owner(&module);
    if !auth_gateway::may_be_data_bucket(&bucket)
        || !owner_ok
        || asked.prefixes.len() > 100
        || !asked.prefixes.iter().all(|p| auth_gateway::valid_prefix(p))
    {
        return refusal(
            StatusCode::UNPROCESSABLE_ENTITY,
            "not a data bucket's name, or not prefixes (folders, each ending in /)",
        );
    }
    if !asked.prefixes.is_empty() {
        let claims = match data.claims(Some(&bucket)).await {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("v1 lake file events: claims: {e}");
                return refusal(StatusCode::SERVICE_UNAVAILABLE, "the claims were not read");
            }
        };
        let covered = |p: &String| {
            claims
                .iter()
                .any(|c| c.module == module && auth_gateway::covers(&c.prefix, p))
        };
        if !asked.prefixes.iter().all(covered) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": "not_claimed",
                             "message": "the module claims no such data bucket and prefix" })),
            )
                .into_response();
        }
    }
    let admin = match admin(&s) {
        Ok(a) => a,
        Err(r) => return *r,
    };
    let events = BucketEvents {
        owner: module.clone(),
        prefixes: asked.prefixes,
    };
    match admin.file_events_bucket(&bucket, &events).await {
        Ok(applied) => {
            tracing::info!(
                module,
                bucket,
                prefixes = applied.prefixes.len(),
                "v1 lake: a bucket's file events set"
            );
            Json(json!({ "owner": applied.owner, "prefixes": applied.prefixes })).into_response()
        }
        Err(e) => failed("bucket", e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_webhook_path_is_the_modules_own_internal_one() {
        assert!(valid_path("/internal/quality/v1/file-events"));
        assert!(!valid_path("/quality/x"));
        assert!(!valid_path("/internal/../x"));
        assert!(!valid_path("/internal/a?b"));
    }
}
