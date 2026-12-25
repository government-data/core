//! A module's notifications (decision 0113): what it tells people in the
//! shell's bell, for its machine client (audience
//! [`crate::platform_v1::AUDIENCE`], as every `/v1` route). The module is
//! the one its client was registered by; it writes only keys under its own
//! name. Feature `notifications` (`/updater/v1/version`).
//!
//! | Call | Does |
//! | ---- | ---- |
//! | `PUT /v1/notifications/{key}` | write the operation under `key` (`<module>:<rest>`) → `{id, changed}` |
//! | `DELETE /v1/notifications/{key}` | remove it → 204 (also when there was none) |
//!
//! `PUT`'s body:
//!
//! ```json
//! {
//!   "state": "running",
//!   "title": {"es": "Corte de clientes", "en": "Customers' cut"},
//!   "detail": {"es": "…", "en": "…"},
//!   "progress": {"stage": {"es": "Extrayendo", "en": "Extracting"}, "step": 2, "steps": 5},
//!   "link": "/apps/quality/datasets/clientes",
//!   "audience": {"action": "quality:ViewResults", "resource": "dataset/clientes"}
//! }
//! ```
//!
//! `state`: running, done, failed or notice. `title` (≤ 200 characters per
//! language) and, when given, `detail` (≤ 2000, new lines kept) and `stage`
//! (≤ 100) in **both** languages. `step` and `steps` go together, `1 ≤
//! step ≤ steps ≤ 1000`. `link`: a path of the shell (starts with one
//! `/`, ≤ 500). `audience`: `"admin"` (the role), or one of the module's
//! own actions on a resource (`*` for the installation). The same body
//! again changes nothing (`changed: false`: no event, its age not
//! renewed). Refusals: 422 `{"error": "<field>: <why>"}`.

use application::notifications::NotificationsService;
use auth_gateway::AuthorizationServer;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::put;
use axum::{Extension, Json, Router};
use domain::notifications::{
    checked_link, Audience, Invalid, NotificationChange, NotificationKey, NotificationState,
    NotificationWrite, Progress, Texts, DETAIL_MAX, STAGE_MAX, TITLE_MAX,
};
use serde::Deserialize;
use serde_json::json;

use crate::platform_v1::{require_module_client, ModuleCaller};
use crate::updater_v1::refusal;

/// What the routes use.
#[derive(Clone)]
struct V1 {
    provider: Option<AuthorizationServer>,
    service: NotificationsService,
}

/// Mount the routes; without a provider every call is a 503.
pub fn routes(provider: Option<AuthorizationServer>, service: NotificationsService) -> Router {
    Router::new()
        .route("/v1/notifications/{key}", put(upsert).delete(remove))
        .with_state(V1 {
            provider: provider.clone(),
            service,
        })
        .layer(axum::middleware::from_fn_with_state(
            provider,
            require_module_client,
        ))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TextsIn {
    es: String,
    en: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProgressIn {
    stage: Option<TextsIn>,
    step: Option<u32>,
    steps: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PermissionIn {
    action: String,
    resource: String,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum AudienceIn {
    Named(String),
    Permission(PermissionIn),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteIn {
    state: String,
    title: TextsIn,
    detail: Option<TextsIn>,
    progress: Option<ProgressIn>,
    link: Option<String>,
    audience: AudienceIn,
}

fn texts(t: &TextsIn, field: &'static str, max: usize, multiline: bool) -> Result<Texts, Invalid> {
    Texts::checked(&t.es, &t.en, field, max, multiline)
}

/// The body as a write under `key`, or why not.
fn write_of(module: &str, key: &str, body: &WriteIn) -> Result<NotificationWrite, Invalid> {
    let key = NotificationKey::parse(module, key)?;
    let progress = match &body.progress {
        Some(p) => {
            let stage = p
                .stage
                .as_ref()
                .map(|s| texts(s, "progress.stage", STAGE_MAX, false))
                .transpose()?;
            Some(Progress::checked(stage, p.step, p.steps)?)
        }
        None => None,
    };
    let audience = match &body.audience {
        AudienceIn::Named(name) if name == domain::notifications::ADMIN_AUDIENCE => Audience::Admin,
        AudienceIn::Named(_) => {
            return Err(Invalid {
                field: "audience",
                why: "unknown",
            })
        }
        AudienceIn::Permission(p) => Audience::checked(module, &p.action, &p.resource)?,
    };
    Ok(NotificationWrite {
        key,
        state: NotificationState::parse(&body.state)?,
        title: texts(&body.title, "title", TITLE_MAX, false)?,
        detail: body
            .detail
            .as_ref()
            .map(|d| texts(d, "detail", DETAIL_MAX, true))
            .transpose()?,
        progress,
        link: body.link.as_deref().map(checked_link).transpose()?,
        audience,
    })
}

fn bad(e: &Invalid) -> Response {
    refusal(
        StatusCode::UNPROCESSABLE_ENTITY,
        format!("{}: {}", e.field, e.why),
    )
}

async fn module_of(v: &V1, caller: &ModuleCaller) -> Result<String, Box<Response>> {
    let provider = v
        .provider
        .as_ref()
        .ok_or_else(|| Box::new(crate::updater_v1::unavailable()))?;
    provider.client_module(&caller.client).await.ok_or_else(|| {
        let why = texts::tr!("api.platform.notAModule");
        Box::new(refusal(StatusCode::FORBIDDEN, why))
    })
}

async fn upsert(
    State(v): State<V1>,
    Extension(caller): Extension<ModuleCaller>,
    Path(key): Path<String>,
    body: Result<Json<WriteIn>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let module = match module_of(&v, &caller).await {
        Ok(m) => m,
        Err(r) => return *r,
    };
    let Ok(Json(body)) = body else {
        return bad(&Invalid {
            field: "body",
            why: "invalid",
        });
    };
    let write = match write_of(&module, &key, &body) {
        Ok(w) => w,
        Err(e) => return bad(&e),
    };
    match v
        .service
        .apply(&NotificationChange::Upsert(Box::new(write)))
        .await
    {
        Ok(Some(w)) => {
            tracing::debug!(module, key, changed = w.changed, "notification written");
            Json(json!({ "id": w.id, "changed": w.changed })).into_response()
        }
        Ok(None) => crate::updater_v1::unavailable(),
        Err(e) => {
            tracing::error!(module, "v1 notifications: {e}");
            crate::updater_v1::unavailable()
        }
    }
}

async fn remove(
    State(v): State<V1>,
    Extension(caller): Extension<ModuleCaller>,
    Path(key): Path<String>,
) -> Response {
    let module = match module_of(&v, &caller).await {
        Ok(m) => m,
        Err(r) => return *r,
    };
    let key = match NotificationKey::parse(&module, &key) {
        Ok(k) => k,
        Err(e) => return bad(&e),
    };
    match v.service.apply(&NotificationChange::Remove(key)).await {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => {
            tracing::error!(module, "v1 notifications: {e}");
            crate::updater_v1::unavailable()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(v: serde_json::Value) -> WriteIn {
        serde_json::from_value(v).unwrap()
    }

    fn base() -> serde_json::Value {
        json!({ "state": "running", "title": {"es": "Corte", "en": "Cut"},
                "audience": {"action": "quality:ViewResults", "resource": "dataset/c"} })
    }

    #[test]
    fn a_module_writes_its_own_keys_and_actions() {
        let w = write_of("quality", "quality:cut:1", &body(base())).unwrap();
        assert_eq!(w.key.producer(), "quality");
        assert_eq!(
            write_of("orchestrator", "quality:cut:1", &body(base()))
                .unwrap_err()
                .field,
            "key"
        );
        let mut other = base();
        other["audience"] = json!({"action": "admin:ManageUsers", "resource": "*"});
        assert_eq!(
            write_of("quality", "quality:cut:1", &body(other))
                .unwrap_err()
                .field,
            "audience.action"
        );
        let mut admin = base();
        admin["audience"] = json!("admin");
        assert_eq!(
            write_of("quality", "quality:cut:1", &body(admin))
                .unwrap()
                .audience,
            Audience::Admin
        );
    }

    #[test]
    fn texts_links_and_steps_are_checked() {
        for (field, value, why) in [
            ("title", json!({"es": "Corte", "en": ""}), "title"),
            ("link", json!("https://evil.example"), "link"),
            ("progress", json!({"step": 3, "steps": 2}), "progress"),
            ("state", json!("cancelled"), "state"),
            ("audience", json!("everyone"), "audience"),
        ] {
            let mut b = base();
            b[field] = value;
            assert_eq!(
                write_of("quality", "quality:cut:1", &body(b))
                    .unwrap_err()
                    .field,
                why
            );
        }
        let mut b = base();
        b["detail"] = json!({"es": "línea\notra", "en": "line\nother"});
        b["link"] = json!("/apps/quality/cuts");
        b["progress"] =
            json!({"stage": {"es": "Extrayendo", "en": "Extracting"}, "step": 2, "steps": 5});
        assert!(write_of("quality", "quality:cut:1", &body(b)).is_ok());
    }
}
