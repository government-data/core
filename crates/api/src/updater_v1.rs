//! `updater/v1` (decision 0003): what the installation's update agent asks
//! government-data, on Traefik's internal entry point with its certificate.
//!
//! | Call                                   | Does                                     |
//! | -------------------------------------- | ---------------------------------------- |
//! | `PUT /updater/v1/state`                | the agent's state, kept for the page     |
//! | `GET /updater/v1/orders`               | the policy and the pending request       |
//! | `PUT /updater/v1/maintenance`          | maintenance begins (`active`) or ends    |
//! | `PUT /updater/v1/modules`              | the installed modules, the whole list    |
//! | `PUT /updater/v1/registry`             | the registry's pull token, held in memory |
//! | `GET /updater/v1/removal/{module}`     | the modules' refusals of its removal     |
//! | `PUT /updater/v1/modules/{name}/role-secrets` | a module's roles' secrets, in memory |
//! | `GET /updater/v1/drain?horizon_secs=N` | what still runs, and whether it drained  |
//! | `GET /updater/v1/modules/{name}/replica` | whether the replica of its data is in sync |
//! | `GET /updater/v1/modules/{name}/gates` | each of its roles' machine, for a route through its gate |
//! | `GET /updater/v1/version`              | the version, its features, whether a registry token is held |
//! | `PUT /updater/v1/modules/{name}/lake-stores` | its stores in the lake ([`crate::updater_v1_lake_stores`]) |
//! | `GET /updater/v1/lake`                 | the main lake's values ([`crate::updater_v1_lake`]) |
//! | `GET /updater/v1/mail`                 | Settings → Mail for a module that sends mail itself ([`crate::updater_v1_mail`]) |
//! | `GET /updater/v1/platform`             | `{timezone}`: the platform's time zone, for a module that shows times itself |
//! | `POST`/`GET /updater/v1/modules/{name}/role-backups…` | a role's volume dumped on its machines ([`crate::updater_v1_role_backups`]) |
//! | `GET /updater/v1/machines/rollout`     | whether each joined machine runs the installed release ([`crate::updater_v1_rollout`]) |
//! | `POST /updater/v1/request`             | "Update now", for a person on the server |
//! | `GET /updater/v1/config-orders/next`, `PUT …/{id}` | Settings → Entity configuration's orders ([`crate::updater_v1_config_orders`]) |
//!
//! They mean what the host daemon's `/internal/*` routes mean, and replace
//! them; those stay, on their own port with their token, for the daemons
//! that still call them. Only the certificate of an approved machine of
//! role `updater` (`server updater-certificate`), passed by Traefik in
//! `X-Forwarded-Tls-Client-Cert`, is accepted (no certificate: `401`;
//! another one: `403`): no session, no CSRF. A
//! refusal is `{"error": …}`, as the agent reads it. Neither the request
//! nor the certificate is logged.

use std::time::Duration;

use application::{
    InstalledModule, MachinesService, MaintenanceError, RegistryToken, UpdatesError, UpdatesService,
};
use auth_gateway::http::client_cert::{ClientCertificateError, ClientCertificates};
use auth_gateway::{Machine, MachineRole};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};

use crate::auth::ClientIp;
use serde::Deserialize;
use serde_json::{json, Value};

/// The protocol's prefix, as the API sees it (Traefik strips `/api`).
pub const PREFIX: &str = "/updater/v1";

/// What this core understands beyond the calls above (quality-sdk decision
/// 0009), so the agent refuses or hides what it would ignore. Each name is
/// added with the calls or fields it stands for.
pub const FEATURES: &[&str] = &[
    "menu-requires",
    // `menu.requires` as a list: any of its actions shows the entry.
    "menu-requires-any",
    "module-permissions",
    "module-clients",
    "agent-audit",
    "registry-credentials",
    "module-removal",
    "module-events",
    "role-secrets",
    "lake-stores",
    "lake-values",
    "machine-hosts",
    "role-backups",
    // `GET /updater/v1/mail` ([`crate::updater_v1_mail`]).
    "module-mail",
    // `GET /updater/v1/platform`: the platform's time zone for modules
    // that ask for it (`settings: [timezone]`, Grafana).
    "module-timezone",
    // `GET /updater/v1/machines/rollout` ([`crate::updater_v1_rollout`]):
    // whether the joined machines run the installed release.
    "role-rollout",
    // `GET`/`POST /updater/v1/machines/renew` ([`crate::updater_v1_rollout`]):
    // the machines' certificates renewed now (`qd renew`).
    "machine-renew",
    // `POST /updater/v1/lake/drbd/rollback` ([`crate::updater_v1_lake`]):
    // an update's rollback point, a copy of the lake kept apart instead of
    // a dump (2026-12-13).
    "lake-rollback-point",
    // `menu.landing` in `PUT /updater/v1/modules` (quality decision 0112):
    // who lands on a module's page, named in `/access/me`.
    "menu-landing",
    // `permissions.labels` in `PUT /updater/v1/modules` and `PUT
    // /v1/labels` (quality decision 0112, ruling 7): words in the
    // permissions' texts.
    "module-labels",
    // `PUT`/`DELETE /v1/notifications/{key}` ([`crate::notifications_v1`],
    // decision 0113): a module's notifications in the shell's bell.
    "notifications",
    // A notification's audience `{"all": [{action, resource}, …]}`: whoever
    // may do every one (migration 0063).
    "notification-audience-all",
    // `GET /updater/v1/config-orders/next`, `PUT …/{id}`
    // ([`crate::updater_v1_config_orders`], decision 0114): a release or a
    // seed asked from Settings → Entity configuration.
    "config-orders",
];

/// The most `PUT /updater/v1/modules` takes: every module with its roles'
/// files (256 KiB each, base64).
const MODULES_BODY_LIMIT: usize = 16 * 1024 * 1024;

/// "Scheduled soon" when the agent does not say: within 30 minutes.
const DEFAULT_HORIZON: Duration = Duration::from_secs(30 * 60);

/// Who may call: the machines and whether the certificate header is read.
#[derive(Clone)]
pub(crate) struct Gate {
    machines: MachinesService,
    certificates: ClientCertificates,
}

/// The agent's machine, as the gate found it, for the calls that record it.
#[derive(Clone)]
pub(crate) struct Caller {
    pub(crate) machine: Machine,
    pub(crate) machines: MachinesService,
}

/// Mount `updater/v1`; `certificates` says whether the client certificate
/// header is trusted.
pub fn routes(
    updates: UpdatesService,
    machines: MachinesService,
    certificates: ClientCertificates,
) -> Router {
    let secrets = Router::new()
        .route("/updater/v1/modules/{name}/role-secrets", put(role_secrets))
        .with_state((updates.clone(), machines.clone()));
    let stores = crate::updater_v1_lake_stores::routes(machines.clone(), certificates.clone());
    let backups = crate::updater_v1_role_backups::routes(
        updates.clone(),
        machines.clone(),
        certificates.clone(),
    );
    let rollout =
        crate::updater_v1_rollout::routes(updates.clone(), machines.clone(), certificates.clone());
    let gate = Gate::new(machines, certificates);
    Router::new()
        .route("/updater/v1/state", put(state))
        .route("/updater/v1/orders", get(orders))
        .route("/updater/v1/maintenance", put(maintenance))
        .route(
            "/updater/v1/modules",
            put(modules).layer(DefaultBodyLimit::max(MODULES_BODY_LIMIT)),
        )
        .route("/updater/v1/registry", put(registry))
        .route("/updater/v1/removal/{module}", get(removal))
        .route("/updater/v1/modules/{name}/replica", get(replica))
        .route(
            "/updater/v1/modules/{name}/gates",
            get(crate::updater_v1_gates::handler),
        )
        .route("/updater/v1/drain", get(drain))
        .route("/updater/v1/version", get(version))
        .route("/updater/v1/platform", get(platform))
        .route("/updater/v1/request", post(request))
        .route(
            "/updater/v1/config-orders/next",
            get(crate::updater_v1_config_orders::next),
        )
        .route(
            "/updater/v1/config-orders/{id}",
            put(crate::updater_v1_config_orders::done),
        )
        .with_state(updates)
        .merge(secrets)
        .layer(axum::middleware::from_fn_with_state(gate, require_updater))
        .merge(stores)
        .merge(backups)
        .merge(rollout)
}

impl Gate {
    pub(crate) fn new(machines: MachinesService, certificates: ClientCertificates) -> Self {
        Self {
            machines,
            certificates,
        }
    }
}

/// Only the update agent's certificate passes.
pub(crate) async fn require_updater(
    State(gate): State<Gate>,
    mut req: Request,
    next: Next,
) -> Response {
    let presented = match gate.certificates.read(req.headers()) {
        Ok(presented) => presented,
        Err(ClientCertificateError::NotTrusted) => {
            let why = texts::tr!("api.machines.certificateNotTrusted");
            return refusal(StatusCode::SERVICE_UNAVAILABLE, why);
        }
        Err(_) => return not_the_agent(),
    };
    match gate.machines.caller(&presented, MachineRole::Updater).await {
        Ok(Some(machine)) => {
            let machines = gate.machines.clone();
            req.extensions_mut().insert(Caller { machine, machines });
            next.run(req).await
        }
        // Another certificate, or one replaced: known, and refused
        // (quality-sdk decision 0013, contract b).
        Ok(None) => refusal(StatusCode::FORBIDDEN, texts::tr!("api.updater.notTheAgent")),
        Err(e) => {
            tracing::error!("updater/v1: the machine of a certificate: {e:?}");
            unavailable()
        }
    }
}

/// `PUT /updater/v1/state`: the agent's state document, stored as it is;
/// what is new in it is notified.
async fn state(State(updates): State<UpdatesService>, Json(body): Json<Value>) -> Response {
    match updates.report(body).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(UpdatesError::Invalid(field, e)) => {
            refusal(StatusCode::BAD_REQUEST, format!("{field}: {e}"))
        }
        Err(e) => {
            tracing::error!("updater/v1 state: {e}");
            unavailable()
        }
    }
}

/// `GET /updater/v1/orders`: `{policy, request}`.
async fn orders(State(updates): State<UpdatesService>) -> Response {
    match updates.agent_orders().await {
        Ok(orders) => Json(orders).into_response(),
        Err(e) => logged_unavailable("orders", &e),
    }
}

#[derive(Debug, Deserialize)]
struct MaintenanceBody {
    active: bool,
    #[serde(default)]
    reason: String,
    /// How long it lasts if nobody ends it (renewed by asking again).
    #[serde(default)]
    secs: u64,
}

/// `PUT /updater/v1/maintenance`: `{"active": true, "reason", "secs"}` or
/// `{"active": false}`; the maintenance in force after it.
async fn maintenance(
    State(updates): State<UpdatesService>,
    Json(body): Json<MaintenanceBody>,
) -> Response {
    if !body.active {
        return match updates.end().await {
            Ok(()) => Json(json!({ "maintenance": null })).into_response(),
            Err(e) => logged_unavailable("maintenance", &e),
        };
    }
    let lasts = Duration::from_secs(body.secs);
    match updates.begin(&body.reason, lasts).await {
        Ok(m) => Json(json!({ "maintenance": m })).into_response(),
        Err(MaintenanceError::Invalid(why)) => refusal(StatusCode::BAD_REQUEST, why),
        Err(MaintenanceError::Unavailable(e)) => logged_unavailable("maintenance", &e),
    }
}

#[derive(Debug, Deserialize)]
struct ModulesBody {
    modules: Vec<InstalledModule>,
}

/// `PUT /updater/v1/modules`: `{"modules": [{name, version, drain_path,
/// route_path?, menu?, permissions?}]}` (`menu`: `{label: {en, es}, path:
/// {en, es}, requires?}`; `permissions`: `{actions, policies}`; `roles`:
/// `[{name, strategy, services, images, files?}]`; `events`: `{provides:
/// [{topic, version, schema}], consumes: [{topic, version}]}`), every
/// installed module; it replaces the list before it. A schema that does not
/// compile refuses the list, which is kept as it was.
async fn modules(State(updates): State<UpdatesService>, Json(body): Json<ModulesBody>) -> Response {
    match updates.set_modules(body.modules).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(UpdatesError::Invalid(field, e)) => {
            refusal(StatusCode::BAD_REQUEST, format!("{field}: {e}"))
        }
        Err(e) => logged_unavailable("modules", &e.to_string()),
    }
}

/// The registry token as the agent hands it.
#[derive(Deserialize)]
struct RegistryBody {
    host: String,
    username: String,
    password: String,
    expires_at: chrono::DateTime<chrono::Utc>,
}

/// `PUT /updater/v1/registry`: `{host, username, password, expires_at}`,
/// the registry's pull token (quality-sdk decision 0013), held in memory in
/// place of the one before; `204`, or `400` and the one held is kept. The
/// body is read here so that no extractor's refusal quotes it.
async fn registry(State(updates): State<UpdatesService>, body: Bytes) -> Response {
    let Ok(body) = serde_json::from_slice::<RegistryBody>(&body) else {
        let why = texts::tr!("api.updater.badRegistryToken");
        return refusal(StatusCode::BAD_REQUEST, why);
    };
    let token = RegistryToken {
        host: body.host,
        username: body.username,
        password: body.password,
        expires_at: body.expires_at,
    };
    match updates.hold_registry_token(token) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => refusal(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

/// A module's roles' secrets as the agent hands them.
#[derive(Deserialize)]
struct RoleSecretsBody {
    roles: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
}

/// `PUT /updater/v1/modules/{name}/role-secrets`: `{"roles": {"<role>":
/// {"<secret>": "<value>"}}}`, the secrets each of the installed module's
/// roles declares (quality-sdk decision 0013), held in memory in place of
/// the module's before; `204`, or `400` and the ones held are kept. The
/// body is read here so that no refusal quotes it. A role that carries the
/// query engine's lake keys (`lake-query-engine-*`) gets its lake user on
/// the main lake (decision 0091, ruling 51); if the lake cannot make it
/// now, it is logged and the secrets are held all the same.
async fn role_secrets(
    State((updates, machines)): State<(UpdatesService, MachinesService)>,
    Path(name): Path<String>,
    body: Bytes,
) -> Response {
    let Ok(body) = serde_json::from_slice::<RoleSecretsBody>(&body) else {
        return refusal(
            StatusCode::BAD_REQUEST,
            texts::tr!("api.updater.badRoleSecrets"),
        );
    };
    let lake_users: Vec<_> = body
        .roles
        .values()
        .filter_map(application::machines::query_engine_keys)
        .collect();
    let roles = body
        .roles
        .into_iter()
        .map(|(role, secrets)| (role, application::RoleSecrets(secrets)))
        .collect();
    match updates.hold_role_secrets(&name, roles).await {
        Ok(()) => {
            for keys in &lake_users {
                let kind = application::lake::LakeCredentialKind::QueryEngine;
                if let Err(e) = machines.ensure_lake_user(kind, keys).await {
                    tracing::warn!(module = %name, error = %e, "the query engine's lake user");
                }
            }
            StatusCode::NO_CONTENT.into_response()
        }
        Err(UpdatesError::Invalid(field, e)) => {
            refusal(StatusCode::BAD_REQUEST, format!("{field}: {e}"))
        }
        Err(e) => logged_unavailable("role-secrets", &e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
struct DrainQuery {
    /// "Scheduled soon": within how many seconds.
    horizon_secs: Option<u64>,
}

/// `GET /updater/v1/drain?horizon_secs=N`: `{drained, running, deploying,
/// scheduled_soon}`, with `queued`, the modules that did not answer
/// (`not_answering`) and the maintenance in force.
async fn drain(State(updates): State<UpdatesService>, Query(q): Query<DrainQuery>) -> Response {
    let horizon = q.horizon_secs.map_or(DEFAULT_HORIZON, Duration::from_secs);
    let status = updates.drain_status(horizon).await;
    let maintenance = match updates.active().await {
        Ok(m) => m,
        Err(e) => return logged_unavailable("drain", &e),
    };
    Json(json!({
        "drained": status.is_drained(),
        "running": status.running,
        "deploying": status.deploying,
        "queued": status.queued,
        "scheduled_soon": status.scheduled_soon,
        "not_answering": &status.not_answering,
        "maintenance": maintenance,
    }))
    .into_response()
}

/// `POST /updater/v1/request`: "Update now" from the server, for a person
/// there (decision 0086), as the web's; `202 {id, at, by}`, `by` the
/// machine's name. Audited as `update_requested`.
async fn request(
    State(updates): State<UpdatesService>,
    Extension(caller): Extension<Caller>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Response {
    let request = match updates.request_from_server(&caller.machine.name).await {
        Ok(request) => request,
        Err(UpdatesError::Conflict(why)) => return refusal(StatusCode::CONFLICT, why),
        Err(e) => return logged_unavailable("request", &e.to_string()),
    };
    let origin = crate::machines::origin(ip, &headers);
    if let Err(e) = caller
        .machines
        .update_requested(&caller.machine, &origin)
        .await
    {
        tracing::warn!("updater/v1 request: the audit could not be recorded: {e:?}");
    }
    (StatusCode::ACCEPTED, Json(json!(request))).into_response()
}

/// `GET /updater/v1/modules/{name}/replica`: `{"state": …}`, whether the
/// replica of the installed module's data is in sync (decision 0078): no
/// warehouse, bucket, endpoint, key or count. A module not installed is
/// `404`.
async fn replica(
    State(updates): State<UpdatesService>,
    Extension(caller): Extension<Caller>,
    Path(name): Path<String>,
) -> Response {
    let installed = match updates.installed_modules().await {
        Ok(installed) => installed,
        Err(e) => return logged_unavailable("replica", &e),
    };
    let Some(module) = installed.into_iter().find(|m| m.name == name) else {
        return refusal(
            StatusCode::NOT_FOUND,
            texts::tr!("api.updater.noSuchModule", name = name),
        );
    };
    let state = caller.machines.replica_sync(&module.provides).await;
    Json(json!({ "state": state.as_str() })).into_response()
}

/// `GET /updater/v1/removal/{module}`: `{"refusals": [{module, reason,
/// counts}]}`, every installed module's refusal of the removal of
/// `module`, asked at its removal path (quality-sdk decision 0015); none:
/// it may be removed. A module that does not answer refuses.
async fn removal(State(updates): State<UpdatesService>, Path(module): Path<String>) -> Response {
    match updates.removal_refusals(&module).await {
        Ok(refusals) => Json(json!({ "refusals": refusals })).into_response(),
        Err(UpdatesError::Invalid(field, e)) => {
            refusal(StatusCode::BAD_REQUEST, format!("{field}: {e}"))
        }
        Err(e) => logged_unavailable("removal", &e.to_string()),
    }
}

/// `GET /updater/v1/version`: `{version, features, registry_token}`.
/// `registry_token` says whether an unexpired registry token is held, never
/// the token: an agent that handed one still valid and reads `false` knows
/// the API restarted and forgot it, and hands it again (quality-sdk
/// decision 0021).
async fn version(State(updates): State<UpdatesService>) -> Json<Value> {
    Json(json!({
        "version": domain::VERSION,
        "features": FEATURES,
        "registry_token": updates.registry_token().is_some(),
    }))
}

/// `GET /updater/v1/platform`: the platform's time zone (decision 0079;
/// UTC when never saved), which the agent writes into the modules that
/// show times themselves, so a change in Settings → Platform reaches them
/// without a reinstall.
async fn platform(State(updates): State<UpdatesService>) -> Response {
    match updates.platform_timezone().await {
        Ok(timezone) => (
            [(axum::http::header::CACHE_CONTROL, "no-store")],
            Json(json!({ "timezone": timezone })),
        )
            .into_response(),
        Err(e) => {
            tracing::warn!("updater/v1 platform: the time zone: {e}");
            unavailable()
        }
    }
}

pub(crate) fn refusal(status: StatusCode, why: impl Into<String>) -> Response {
    (status, Json(json!({ "error": why.into() }))).into_response()
}

fn not_the_agent() -> Response {
    refusal(
        StatusCode::UNAUTHORIZED,
        texts::tr!("api.updater.notTheAgent"),
    )
}

pub(crate) fn unavailable() -> Response {
    let why = texts::tr!("api.updater.unavailable");
    refusal(StatusCode::SERVICE_UNAVAILABLE, why)
}

fn logged_unavailable(call: &str, e: &str) -> Response {
    tracing::error!("updater/v1 {call}: {e}");
    unavailable()
}
