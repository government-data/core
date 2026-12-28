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
//!   "facts": [{"label": {"es": "Registros", "en": "Records"}, "value": "394619"}],
//!   "audience": {"action": "quality:ViewResults", "resource": "dataset/clientes"}
//! }
//! ```
//!
//! `state`: running, done, failed or notice. `title` (≤ 200 characters per
//! language) and, when given, `detail` (≤ 2000, new lines kept) and `stage`
//! (≤ 100) in **both** languages. `step` and `steps` go together, `1 ≤
//! step ≤ steps ≤ 1000`. `link`: a path of the shell (starts with one
//! `/`, ≤ 500). `facts` (optional, ≤ 12): what the bell lists when the
//! notification is opened, each a `label` in both languages (≤ 60, one
//! line) and a `value` shown as plain text (≤ 300, one line, no HTML tag
//! nor Markdown link: refused as `facts.value: markup`); a fact's `kind`
//! may say `time` (an RFC 3339 moment, kept in UTC, shown in the reader's
//! language and zone; `facts.value: time` when it is not one) or `link` (a
//! path of the shell the bell offers to open; `facts.value: link`).
//! `audience`: `"admin"` (the role), or one of the module's
//! own actions on a resource (`*` for the installation), or an action of
//! another installed module that relies on a capability this one provides
//! (one of its machine clients requires it: quality requires
//! `orchestration`, so the orchestrator may name `quality:ViewSources` on
//! `source/<s>` for quality's process of a source, quality decision 0118). The same body
//! again changes nothing (`changed: false`: no event, its age not
//! renewed). Refusals: 422 `{"error": "<field>: <why>"}`; 409
//! `{"error": "module: not_installed"}` once the module was removed (its
//! notifications left the bell with it, decision 0113).

use application::notifications::NotificationsService;
use application::UpdatesService;
use auth_gateway::AuthorizationServer;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::put;
use axum::{Extension, Json, Router};
use domain::notifications::{
    checked_facts, checked_link, Audience, Fact, FactKind, Invalid, NotificationChange,
    NotificationKey, NotificationState, NotificationWrite, Progress, Texts, DETAIL_MAX, STAGE_MAX,
    TITLE_MAX,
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
    /// The installed modules, to know which rely on the caller; without
    /// it a module names only its own actions.
    updates: Option<UpdatesService>,
}

/// Mount the routes; without a provider every call is a 503.
pub fn routes(
    provider: Option<AuthorizationServer>,
    service: NotificationsService,
    updates: Option<UpdatesService>,
) -> Router {
    Router::new()
        .route("/v1/notifications/{key}", put(upsert).delete(remove))
        .with_state(V1 {
            provider: provider.clone(),
            service,
            updates,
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
struct FactIn {
    label: TextsIn,
    value: String,
    /// `text` (none), `time` (RFC 3339, kept in UTC) or `link`.
    kind: Option<String>,
}

/// A time fact's value as kept: RFC 3339 read, written in UTC
/// (`YYYY-MM-DDTHH:MM:SSZ`); left as given when it is not one (refused
/// then as `facts.value: time`).
fn fact_time(raw: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(raw.trim()).map_or_else(
        |_| raw.to_string(),
        |t| {
            t.with_timezone(&chrono::Utc)
                .format("%Y-%m-%dT%H:%M:%SZ")
                .to_string()
        },
    )
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PermissionIn {
    action: String,
    resource: String,
}

/// `{"all": [{action, resource}, …]}`: whoever may do every one.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AllOfIn {
    all: Vec<PermissionIn>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum AudienceIn {
    Named(String),
    Permission(PermissionIn),
    AllOf(AllOfIn),
}

impl AudienceIn {
    /// The actions it names.
    fn actions(&self) -> Vec<&str> {
        match self {
            Self::Named(_) => Vec::new(),
            Self::Permission(p) => vec![p.action.as_str()],
            Self::AllOf(a) => a.all.iter().map(|p| p.action.as_str()).collect(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteIn {
    state: String,
    title: TextsIn,
    detail: Option<TextsIn>,
    progress: Option<ProgressIn>,
    link: Option<String>,
    facts: Option<Vec<FactIn>>,
    audience: AudienceIn,
}

fn texts(t: &TextsIn, field: &'static str, max: usize, multiline: bool) -> Result<Texts, Invalid> {
    Texts::checked(&t.es, &t.en, field, max, multiline)
}

fn facts_of(facts: Option<&[FactIn]>) -> Result<Vec<Fact>, Invalid> {
    let facts = facts.unwrap_or_default();
    if facts.len() > domain::notifications::FACTS_MAX {
        return Err(Invalid {
            field: "facts",
            why: "length",
        });
    }
    let facts = facts
        .iter()
        .map(|f| {
            let kind = f
                .kind
                .as_deref()
                .map_or(Ok(FactKind::Text), FactKind::parse)?;
            let value = if kind == FactKind::Time {
                fact_time(&f.value)
            } else {
                f.value.clone()
            };
            Fact::checked_kind(&f.label.es, &f.label.en, &value, kind)
        })
        .collect::<Result<Vec<_>, _>>()?;
    checked_facts(facts)
}

/// The body as a write under `key`, or why not; `also`: other modules'
/// actions the audience may name ([`relying_actions`]).
fn write_of(
    module: &str,
    key: &str,
    body: &WriteIn,
    also: &[String],
) -> Result<NotificationWrite, Invalid> {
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
        AudienceIn::Permission(p) => Audience::checked_also(module, &p.action, &p.resource, also)?,
        AudienceIn::AllOf(a) => {
            let all: Vec<(&str, &str)> = a
                .all
                .iter()
                .map(|p| (p.action.as_str(), p.resource.as_str()))
                .collect();
            Audience::all_of(module, &all, also)?
        }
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
        facts: facts_of(body.facts.as_deref())?,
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

/// The actions of every other installed module that relies on a
/// capability `module` provides (one of its machine clients requires it):
/// the ones `module`'s audiences may name besides its own. None when the
/// modules cannot be read (logged): the module names only its own then.
async fn relying_actions(v: &V1, module: &str) -> Vec<String> {
    let (Some(provider), Some(updates)) = (&v.provider, &v.updates) else {
        return Vec::new();
    };
    let (installed, declared) =
        match tokio::try_join!(updates.installed_modules(), updates.declared_modules()) {
            Ok(both) => both,
            Err(e) => {
                tracing::warn!(module, "v1 notifications: the installed modules: {e}");
                return Vec::new();
            }
        };
    let provides: Vec<&String> = installed
        .iter()
        .filter(|m| m.name == module)
        .flat_map(|m| m.provides.iter())
        .collect();
    if provides.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for d in declared.iter().filter(|d| d.installed && d.name != module) {
        let relies = provider
            .module_machine_clients(&d.name)
            .await
            .iter()
            .any(|(_, requires)| requires.iter().any(|r| provides.contains(&r)));
        if relies {
            out.extend(d.permissions.actions.iter().map(|a| a.name.clone()));
        }
    }
    out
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
    let own = format!("{module}:");
    let also = if body.audience.actions().iter().any(|a| !a.starts_with(&own)) {
        relying_actions(&v, &module).await
    } else {
        Vec::new()
    };
    let write = match write_of(&module, &key, &body, &also) {
        Ok(w) => w,
        Err(e) => return bad(&e),
    };
    if !v.service.module_may_write(&module).await {
        return refusal(StatusCode::CONFLICT, "module: not_installed".to_string());
    }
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
    fn an_audience_may_name_several_permissions_all_needed() {
        let mut b = base();
        b["audience"] = json!({"all": [
            {"action": "quality:ManageSources", "resource": "source/a"},
            {"action": "quality:ManageSources", "resource": "source/b"}
        ]});
        assert_eq!(
            write_of("quality", "quality:same-engine:a:b", &body(b.clone()), &[])
                .unwrap()
                .audience,
            Audience::AllOf(vec![
                ("quality:ManageSources".into(), "source/a".into()),
                ("quality:ManageSources".into(), "source/b".into())
            ])
        );
        b["audience"]["all"][1]["action"] = json!("admin:Configure");
        assert!(write_of("quality", "quality:same-engine:a:b", &body(b.clone()), &[]).is_err());
        b["audience"] = json!({"all": []});
        assert!(write_of("quality", "quality:same-engine:a:b", &body(b), &[]).is_err());
    }

    #[test]
    fn a_module_writes_its_own_keys_and_actions() {
        let w = write_of("quality", "quality:cut:1", &body(base()), &[]).unwrap();
        assert_eq!(w.key.producer(), "quality");
        assert_eq!(
            write_of("orchestrator", "quality:cut:1", &body(base()), &[])
                .unwrap_err()
                .field,
            "key"
        );
        let mut other = base();
        other["audience"] = json!({"action": "admin:ManageUsers", "resource": "*"});
        assert_eq!(
            write_of("quality", "quality:cut:1", &body(other), &[])
                .unwrap_err()
                .field,
            "audience.action"
        );
        let mut relying = base();
        relying["audience"] = json!({"action": "quality:ViewSources", "resource": "source/s"});
        assert!(write_of(
            "orchestrator",
            "orchestrator:run:1",
            &body(relying.clone()),
            &[]
        )
        .is_err());
        assert!(write_of(
            "orchestrator",
            "orchestrator:run:1",
            &body(relying),
            &["quality:ViewSources".to_string()]
        )
        .is_ok());
        let mut admin = base();
        admin["audience"] = json!("admin");
        assert_eq!(
            write_of("quality", "quality:cut:1", &body(admin), &[])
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
                write_of("quality", "quality:cut:1", &body(b), &[])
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
        assert!(write_of("quality", "quality:cut:1", &body(b), &[]).is_ok());
    }

    #[test]
    fn facts_are_optional_and_checked() {
        assert!(write_of("quality", "quality:cut:1", &body(base()), &[])
            .unwrap()
            .facts
            .is_empty());
        let fact = json!({"label": {"es": "Registros", "en": "Records"}, "value": "970"});
        let mut b = base();
        b["facts"] = json!([fact]);
        let w = write_of("quality", "quality:cut:1", &body(b), &[]).unwrap();
        assert_eq!(w.facts[0].label.en, "Records");
        assert_eq!(w.facts[0].value, "970");
        for (facts, why) in [
            (json!(vec![fact.clone(); 13]), "facts: length"),
            (
                json!([{"label": {"es": "", "en": "R"}, "value": "1"}]),
                "facts.label: empty",
            ),
            (
                json!([{"label": {"es": "R", "en": "R"}, "value": "<a href=x>"}]),
                "facts.value: markup",
            ),
            (
                json!([{"label": {"es": "R", "en": "R"}, "value": "x".repeat(301)}]),
                "facts.value: length",
            ),
        ] {
            let mut b = base();
            b["facts"] = facts;
            let e = write_of("quality", "quality:cut:1", &body(b), &[]).unwrap_err();
            assert_eq!(format!("{}: {}", e.field, e.why), why);
        }
        // A fact with other fields is not understood (the body is refused).
        let mut b = base();
        b["facts"] = json!([{"label": {"es": "R", "en": "R"}, "value": "1", "href": "/x"}]);
        assert!(serde_json::from_value::<WriteIn>(b).is_err());
    }
}
