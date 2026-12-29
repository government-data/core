//! The applications the session holder can go to: `/settings/account/apps`
//! (any session).

use std::collections::BTreeSet;
use std::sync::Arc;

use application::{InstalledModule, MenuRequires, UpdatesService};
use auth_gateway::http::rbac::ActorResolver;
use axum::extract::Path;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde_json::{json, Value};

use crate::session::CurrentSession;

/// This installation's applications (those registered with
/// `server oidc-client … --home URL`), in the request extensions.
#[derive(Clone)]
pub struct LocalApps(pub Arc<dyn auth_gateway::OidcClientRegistry>);

impl std::fmt::Debug for LocalApps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LocalApps")
    }
}

/// The installed modules as the update agent tells them (quality-sdk
/// decision 0002): those with a menu entry are offered in the list, in the
/// request's language. In the request extensions.
#[derive(Clone)]
pub struct InstalledModules(pub UpdatesService);

impl std::fmt::Debug for InstalledModules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InstalledModules")
    }
}

/// The installed modules with a menu entry the session's person may see,
/// as entries of the list (`kind: module`): their label and page in the
/// request's language, opened on this site.
async fn module_apps(modules: Option<&InstalledModules>, actor: Option<&iam::Actor>) -> Vec<Value> {
    let Some(InstalledModules(updates)) = modules else {
        return Vec::new();
    };
    match updates.installed_modules().await {
        Ok(modules) => module_entries(modules, texts::current().code(), actor),
        Err(e) => {
            tracing::warn!("installed modules: {e}");
            Vec::new()
        }
    }
}

/// The entries of the modules that have a menu entry, in `language`. An
/// entry with `requires` is shown only to an `actor` who holds that action
/// on some resource (quality-sdk decision 0009); an action neither the core
/// nor an installed module declares hides it, as does no actor. It hides a
/// link and grants nothing.
fn module_entries(
    modules: Vec<InstalledModule>,
    language: &str,
    actor: Option<&iam::Actor>,
) -> Vec<Value> {
    let declared: BTreeSet<String> = modules
        .iter()
        .flat_map(|m| m.permissions.iter().flat_map(|p| &p.actions))
        .map(|a| a.name.clone())
        .collect();
    let holds = |action: &str| {
        let known = iam::catalog::action(action).is_some() || declared.contains(action);
        known && actor.is_some_and(|a| a.can_some(action))
    };
    modules
        .into_iter()
        .filter_map(|m| {
            let menu = m.menu?;
            let any = |r: &MenuRequires| r.actions().iter().any(|a| holds(a));
            if menu.requires.as_ref().is_some_and(|r| !any(r)) {
                return None;
            }
            let mut entry = json!({
                "kind": "module",
                "id": m.name,
                "name": menu.label.get(language),
                "detail": "",
                "url": menu.path.get(language),
            });
            if menu.icon.is_some() {
                entry["icon"] = json!(icon_path(&m.name));
            }
            // How its page follows the shell's theme and language in its
            // frame (decision 0094), as the core checked it.
            if let Some(frame) = &menu.frame {
                entry["frame"] = json!(frame);
            }
            Some(entry)
        })
        .collect()
}

/// Where this site serves a module's icon (quality-sdk decision 0022).
fn icon_path(module: &str) -> String {
    format!("/api/settings/account/apps/{module}/icon")
}

/// `GET /settings/account/apps/{module}/icon`: the installed module's menu
/// icon, an SVG served on this site with a policy that runs nothing and
/// loads nothing (quality-sdk decision 0022); `404` without one.
pub(super) async fn module_icon(
    Path(module): Path<String>,
    modules: Option<Extension<InstalledModules>>,
) -> Response {
    let Some(Extension(InstalledModules(updates))) = modules else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let icon = match updates.installed_modules().await {
        Ok(modules) => modules
            .into_iter()
            .find(|m| m.name == module)
            .and_then(|m| m.menu?.icon),
        Err(e) => {
            tracing::warn!("installed modules: {e}");
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    };
    match icon {
        Some(svg) => icon_response(svg),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// An icon's SVG with the headers that keep it an image.
fn icon_response(svg: String) -> Response {
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; style-src 'unsafe-inline'",
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CACHE_CONTROL, "private, no-cache"),
        ],
        svg,
    )
        .into_response()
}

/// The ones that sign in with this installation, as entries of the list
/// (`kind: app`).
async fn local_apps(local: Option<&LocalApps>) -> Vec<Value> {
    let Some(LocalApps(registry)) = local else {
        return Vec::new();
    };
    match registry.listed().await {
        Ok(apps) => apps
            .into_iter()
            .filter(|a| a.url.starts_with("https://"))
            .map(|a| {
                json!({
                    "kind": "app",
                    "id": a.id,
                    "name": a.name,
                    "detail": a.detail,
                    "url": a.url,
                    "icon": a.icon.filter(|i| i.starts_with("https://")),
                })
            })
            .collect(),
        Err(e) => {
            tracing::warn!("local apps: {e}");
            Vec::new()
        }
    }
}

/// `GET /settings/account/apps`: where else the session holder can go: this
/// installation's modules with a menu entry (the user guide…) and
/// applications (the lake console…).
pub(super) async fn account_apps(
    Extension(session): Extension<CurrentSession>,
    local: Option<Extension<LocalApps>>,
    modules: Option<Extension<InstalledModules>>,
    resolver: Option<Extension<ActorResolver>>,
) -> Json<Value> {
    let actor = match resolver {
        Some(Extension(resolver)) => resolver.0.actor(&session).await.ok(),
        None => None,
    };
    let mut apps = module_apps(modules.as_ref().map(|e| &e.0), actor.as_ref()).await;
    apps.append(&mut local_apps(local.as_ref().map(|e| &e.0)).await);
    Json(json!({ "apps": apps }))
}

#[cfg(test)]
mod tests {
    use application::{InLanguages, ModuleAction, ModuleMenu, ModulePermissions};

    use super::*;

    fn module(name: &str, menu: Option<ModuleMenu>) -> InstalledModule {
        InstalledModule {
            internal_hosts: Vec::new(),
            capabilities: Vec::new(),
            name: name.into(),
            version: "1.0.0".into(),
            drain_path: None,
            route_path: menu.as_ref().map(|_| format!("/{name}")),
            menu,
            permissions: None,
            provides: Vec::new(),
            roles: Vec::new(),
            declared_roles: None,
            removal_path: None,
            events: None,
        }
    }

    #[test]
    fn only_modules_with_a_menu_entry_are_offered_in_the_language() {
        let guide = ModuleMenu {
            label: InLanguages {
                en: "User guide".into(),
                es: "Guía de usuario".into(),
            },
            path: InLanguages {
                en: "/docs/".into(),
                es: "/docs/es/".into(),
            },
            requires: None,
            icon: None,
            frame: None,
            landing: None,
        };
        let modules = vec![module("government-data", None), module("docs", Some(guide))];
        assert_eq!(
            module_entries(modules.clone(), "es", None),
            [
                json!({ "kind": "module", "id": "docs", "name": "Guía de usuario",
                     "detail": "", "url": "/docs/es/" })
            ]
        );
        assert_eq!(module_entries(modules, "en", None)[0]["url"], "/docs/");
        assert!(module_entries(vec![module("government-data", None)], "en", None).is_empty());
    }

    fn analytics(requires: &str) -> InstalledModule {
        let text = |t: &str| InLanguages {
            en: t.into(),
            es: t.into(),
        };
        let mut m = module(
            "bi-superset",
            Some(ModuleMenu {
                label: text("Analytics"),
                path: text("/bi-superset/"),
                requires: Some(MenuRequires::One(requires.into())),
                icon: None,
                frame: None,
                landing: None,
            }),
        );
        m.permissions = Some(ModulePermissions {
            actions: vec![ModuleAction {
                name: "bi-superset:Author".into(),
                description: text("Create charts"),
                resource: None,
                formerly: Vec::new(),
            }],
            policies: vec![],
            labels: None,
        });
        m
    }

    fn holding(actions: &[&str]) -> iam::Actor {
        let policy = iam::Policy {
            name: "p".into(),
            description: String::new(),
            statements: vec![iam::Statement::allow(actions, &["*"])],
            managed: false,
        };
        iam::Actor::account("ana", false, iam::Permissions::from_policies(&[policy]))
    }

    #[test]
    fn an_entry_that_requires_any_of_several_is_shown_to_who_holds_one() {
        let mut bi = analytics("bi-superset:Author");
        bi.menu.as_mut().unwrap().requires = Some(MenuRequires::AnyOf(vec![
            "quality:ViewResults".into(),
            "bi-superset:Author".into(),
        ]));
        let mut quality = module("quality", None);
        quality.permissions = Some(ModulePermissions {
            actions: vec![ModuleAction {
                name: "quality:ViewResults".into(),
                description: InLanguages {
                    en: "See results".into(),
                    es: "Ver resultados".into(),
                },
                resource: None,
                formerly: Vec::new(),
            }],
            policies: vec![],
            labels: None,
        });
        let shown = |actor: &iam::Actor, with_quality: bool| {
            let mut modules = vec![bi.clone()];
            if with_quality {
                modules.push(quality.clone());
            }
            !module_entries(modules, "en", Some(actor)).is_empty()
        };
        let viewer = holding(&["quality:ViewResults"]);
        let author = holding(&["bi-superset:Author"]);
        let neither = holding(&["admin:ViewAudit"]);
        assert!(shown(&viewer, true), "a results viewer");
        assert!(shown(&author, true), "an author");
        assert!(!shown(&neither, true));
        assert!(
            !shown(&viewer, false),
            "an action no installed module declares gives nothing"
        );
    }

    #[test]
    fn an_entry_that_requires_an_action_is_shown_only_to_who_holds_it() {
        let shown = |requires: &str, actor: Option<&iam::Actor>| {
            !module_entries(vec![analytics(requires)], "en", actor).is_empty()
        };
        let author = holding(&["bi-superset:Author"]);
        let viewer = holding(&["admin:ViewAudit"]);
        assert!(shown("bi-superset:Author", Some(&author)));
        assert!(!shown("bi-superset:Author", Some(&viewer)));
        assert!(!shown("bi-superset:Author", None), "no actor, hidden");
        assert!(shown("admin:ViewAudit", Some(&viewer)), "a core action");
        let everything = holding(&["*"]);
        assert!(shown("bi-superset:Author", Some(&everything)));
        assert!(
            !shown("bi-superset:Fly", Some(&everything)),
            "unknown hides"
        );
        let admin = iam::Actor::account("root", true, iam::Permissions::default());
        assert!(shown("bi-superset:Author", Some(&admin)));
        assert!(!shown("other:Author", Some(&admin)), "unknown hides");
    }

    #[test]
    fn a_module_with_an_icon_names_where_this_site_serves_it() {
        let mut with_icon = analytics("admin:ViewAudit");
        with_icon.menu.as_mut().unwrap().icon = Some("<svg/>".into());
        let viewer = holding(&["admin:ViewAudit"]);
        let entries = module_entries(vec![with_icon], "en", Some(&viewer));
        assert_eq!(
            entries[0]["icon"],
            "/api/settings/account/apps/bi-superset/icon"
        );
        let plain = module_entries(vec![analytics("admin:ViewAudit")], "en", Some(&viewer));
        assert!(plain[0].get("icon").is_none());
    }

    #[test]
    fn a_module_entry_carries_its_frame() {
        let mut framed = analytics("admin:ViewAudit");
        let frame = json!({
            "lang": { "values": { "es": "es-ES" }, "storage": { "lang": "{lang}" },
                      "request": { "method": "GET", "path": "lang/{lang}" }, "reload": true },
            "bar": { "selector": "#main-menu", "hide": ["#main-menu li:has(.f16)"], "room": 10 },
        });
        framed.menu.as_mut().unwrap().frame = Some(serde_json::from_value(frame.clone()).unwrap());
        let viewer = holding(&["admin:ViewAudit"]);
        let entries = module_entries(vec![framed], "en", Some(&viewer));
        assert_eq!(entries[0]["frame"], frame);
        let plain = module_entries(vec![analytics("admin:ViewAudit")], "en", Some(&viewer));
        assert!(plain[0].get("frame").is_none());
    }

    #[test]
    fn an_icon_is_served_as_an_image_that_runs_nothing() {
        let r = icon_response("<svg/>".into());
        let h = r.headers();
        assert_eq!(h[header::CONTENT_TYPE], "image/svg+xml");
        assert_eq!(
            h[header::CONTENT_SECURITY_POLICY],
            "default-src 'none'; style-src 'unsafe-inline'"
        );
        assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    }
}
