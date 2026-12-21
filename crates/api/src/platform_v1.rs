//! `/v1/…` (quality-sdk decision 0002, "Talking to each other"): what an
//! installed module asks the core, over Traefik's internal entry point,
//! with an access token of its machine client (`client_credentials`,
//! `<module>-machine`, quality-sdk decision 0009) issued for the audience
//! [`AUDIENCE`]. No session, no CSRF. Refusals are `{"error": …}`; neither
//! the token nor the request is logged.
//!
//! | Call               | Does                                                 |
//! | ------------------ | ---------------------------------------------------- |
//! | `GET /v1/modules`  | the installed modules, as the update agent told them, with what they provide and their machine clients |
//! | `GET /v1/iam/effective?subject=<id>[&service_account=<id>]` | which of the module's actions a person (or their service account's token) holds |

use application::UpdatesService;
use auth_gateway::AuthorizationServer;
use axum::extract::{Query, Request, State};
use axum::http::header::AUTHORIZATION;
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use serde::Deserialize;
use serde_json::json;

use crate::updater_v1::refusal;

/// The audience a module's machine client asks its token for, to call
/// the core.
pub const AUDIENCE: &str = "core";

/// The machine client that calls, as its token names it.
#[derive(Debug, Clone)]
pub struct ModuleCaller {
    pub client: String,
}

/// Mount `/v1/…`; `provider` is `None` without `OIDC_SIGNING_KEY`, and
/// then every call is a 503.
pub fn routes(provider: Option<AuthorizationServer>, updates: UpdatesService) -> Router {
    let effective = Effective {
        provider: provider.clone(),
        updates: updates.clone(),
    };
    Router::new()
        .route("/v1/modules", get(modules))
        .with_state((updates, provider.clone()))
        .merge(
            Router::new()
                .route("/v1/iam/effective", get(iam_effective))
                .with_state(effective),
        )
        .layer(axum::middleware::from_fn_with_state(
            provider,
            require_module_client,
        ))
}

/// Only a live machine token of this installation for [`AUDIENCE`] passes.
pub async fn require_module_client(
    State(provider): State<Option<AuthorizationServer>>,
    mut req: Request,
    next: Next,
) -> Response {
    let Some(provider) = provider else {
        let why = texts::tr!("api.updater.noProvider");
        return refusal(StatusCode::SERVICE_UNAVAILABLE, why);
    };
    let client = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .and_then(|token| provider.machine_client(token, AUDIENCE));
    match client {
        Some(client) => {
            req.extensions_mut().insert(ModuleCaller { client });
            next.run(req).await
        }
        None => refusal(
            StatusCode::UNAUTHORIZED,
            texts::tr!("api.platform.notAModuleClient"),
        ),
    }
}

/// `GET /v1/modules`: `{"modules": [{name, version, provides,
/// machine_clients: [{id, requires}]}]}`, every installed module as the
/// update agent last told them (quality-sdk decision 0015: a module treats
/// another as installed only while this lists it), with the capabilities it
/// provides and the machine clients it registered, each with what its
/// module requires: who a module lets call it (decision 0107).
async fn modules(
    State((updates, provider)): State<(UpdatesService, Option<AuthorizationServer>)>,
) -> Response {
    let installed = match updates.installed_modules().await {
        Ok(modules) => modules,
        Err(e) => {
            tracing::error!("v1 modules: {e}");
            return crate::updater_v1::unavailable();
        }
    };
    let mut modules = Vec::new();
    for m in &installed {
        let clients = match &provider {
            Some(p) => p.module_machine_clients(&m.name).await,
            None => Vec::new(),
        };
        let clients: Vec<_> = clients
            .into_iter()
            .map(|(id, requires)| json!({ "id": id, "requires": requires }))
            .collect();
        modules.push(json!({ "name": m.name, "version": m.version,
                             "provides": m.provides, "machine_clients": clients }));
    }
    Json(json!({ "modules": modules })).into_response()
}

/// What `iam/effective` reads: the provider (who the person is and what
/// they hold) and the modules' declared actions.
#[derive(Clone)]
struct Effective {
    provider: Option<AuthorizationServer>,
    updates: UpdatesService,
}

#[derive(Deserialize)]
struct SubjectQuery {
    /// The person's account id, as the `sub` of their tokens.
    subject: String,
    /// The service account whose token the module's gate let through for
    /// `subject` (`X-Auth-Service-Account`), if one did.
    service_account: Option<String>,
}

/// `GET /v1/iam/effective?subject=<account id>`: `{"subject", "actions",
/// "everything", "statements"}`. `actions`: which of the calling module's
/// own actions (its manifest's `permissions.actions`) the person holds now
/// on some resource, by the core's IAM (deny unless allowed, an explicit
/// deny wins). `everything`: the `admin` role, every action on every
/// resource. `statements`: the person's statements that speak of those
/// actions, narrowed to them (`{effect: "Allow" or "Deny", actions,
/// resources}`, resources as
/// patterns), for the module to check an action on one of its resources
/// itself (decision 0107). The module is its machine client's, never one it
/// names. A module caches the answer at most 60 s. No such account: `404`;
/// a client no module registered: `403`.
///
/// With `service_account` (quality decision 0114, point 4: the gate handed
/// `X-Auth-Service-Account`): what the token may, `"service_account"` named
/// and `"ceiling"` the service account's own statements, narrowed the same
/// way (`null`: none of its own, its owner's apply; `[]`: nothing): an
/// action is allowed only when `everything` or `statements` allow it *and*
/// `ceiling` does. `actions` already counts both. Not a live service
/// account of `subject`'s (gone, disabled, expired, another's): `404`.
async fn iam_effective(
    State(e): State<Effective>,
    Extension(caller): Extension<ModuleCaller>,
    Query(q): Query<SubjectQuery>,
) -> Response {
    let Some(provider) = e.provider else {
        return refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            texts::tr!("api.updater.noProvider"),
        );
    };
    let Some(module) = provider.client_module(&caller.client).await else {
        return refusal(StatusCode::FORBIDDEN, texts::tr!("api.platform.notAModule"));
    };
    let declared = match e.updates.declared_modules().await {
        Ok(declared) => declared,
        Err(err) => {
            tracing::error!("v1 iam/effective: {err}");
            return crate::updater_v1::unavailable();
        }
    };
    let actions: Vec<String> = declared
        .into_iter()
        .filter(|d| d.name == module && d.installed)
        .flat_map(|d| d.permissions.actions)
        .map(|a| a.name)
        .collect();
    if let Some(sa) = q.service_account.as_deref().filter(|s| !s.is_empty()) {
        return through_service_account(&provider, &q.subject, sa, &actions).await;
    }
    let held = match provider.held_actions(&q.subject, &actions).await {
        Ok(Some(held)) => held,
        Ok(None) => {
            return refusal(
                StatusCode::NOT_FOUND,
                texts::tr!("api.platform.noSuchSubject"),
            )
        }
        Err(err) => {
            tracing::error!("v1 iam/effective: what a person holds: {err}");
            return crate::updater_v1::unavailable();
        }
    };
    match provider.held_statements(&q.subject, &actions).await {
        Ok(Some(s)) => Json(json!({
            "subject": q.subject,
            "actions": held,
            "everything": s.everything,
            "statements": s.statements,
        }))
        .into_response(),
        Ok(None) => refusal(
            StatusCode::NOT_FOUND,
            texts::tr!("api.platform.noSuchSubject"),
        ),
        Err(err) => {
            tracing::error!("v1 iam/effective: on which resources: {err}");
            crate::updater_v1::unavailable()
        }
    }
}

/// `iam/effective` for a service account's token.
async fn through_service_account(
    provider: &AuthorizationServer,
    subject: &str,
    service_account: &str,
    actions: &[String],
) -> Response {
    match provider
        .held_through_service_account(subject, service_account, actions)
        .await
    {
        Ok(Some((held, s))) => Json(json!({
            "subject": subject,
            "service_account": service_account,
            "actions": held,
            "everything": s.everything,
            "statements": s.statements,
            "ceiling": s.ceiling,
        }))
        .into_response(),
        Ok(None) => refusal(
            StatusCode::NOT_FOUND,
            texts::tr!("api.platform.noSuchServiceAccount"),
        ),
        Err(err) => {
            tracing::error!("v1 iam/effective: through a service account: {err}");
            crate::updater_v1::unavailable()
        }
    }
}
