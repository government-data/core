//! `GET /internal/machines/registry` (quality-sdk decision 0013): a joined,
//! approved machine asks for the registry's pull token and the images of
//! its role, with its certificate on Traefik's internal entry point, as it
//! renews. The role is the certificate's; the images are those of every
//! installed module's role of that name. Answered with `Cache-Control:
//! no-store`; the token is never logged nor audited.

use application::{GrantRefusal, MachinesService, RegistryCaller, RegistryOutcome, UpdatesService};
use auth_gateway::http::client_cert::{ClientCertificateError, ClientCertificates};
use auth_gateway::MachineCertificate;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use serde::Serialize;
use serde_json::json;
use utoipa::ToSchema;

use super::origin;
use crate::auth::ClientIp;

/// The path, as the API sees it (Traefik strips `/api`).
pub const REGISTRY_PATH: &str = "/internal/machines/registry";

/// The 403's `reason` for a machine not approved yet: the node agent asks
/// again within a minute instead of hours.
pub const PENDING: &str = "pending";

/// What the route reads: the machines and the installed modules.
#[derive(Clone)]
struct Registry {
    machines: MachinesService,
    updates: UpdatesService,
    settings: super::role_values::RoleSettings,
}

/// Mount the route; `certificates` says whether the client certificate
/// header is trusted.
pub fn routes(
    machines: MachinesService,
    updates: UpdatesService,
    certificates: ClientCertificates,
    settings: super::role_values::RoleSettings,
) -> Router {
    // The same values for a module of the master, read by the update agent
    // (quality-sdk decision 0019, Open 1).
    let lake =
        crate::updater_v1_lake::routes(machines.clone(), certificates.clone(), settings.clone());
    let backups = super::role_backups::routes(machines.clone(), updates.clone());
    let state = super::role_state::routes(machines.clone(), updates.clone());
    Router::new()
        .route(REGISTRY_PATH, get(registry_handler))
        .with_state(Registry {
            machines,
            updates,
            settings,
        })
        .merge(backups)
        .merge(state)
        .layer(Extension(certificates))
        .merge(lake)
}

/// The registry's pull token and the role's images.
#[derive(Serialize, ToSchema)]
pub struct RegistryOut {
    /// The registry's DNS name and port when not 443 (`host[:port]`).
    host: String,
    username: String,
    password: String,
    /// RFC 3339.
    expires_at: String,
    /// `<host>/<path>@sha256:<64 hex>`, sorted, each once.
    images: Vec<String>,
    /// Each installed module that declares the role, by name: what the
    /// machine runs of it.
    modules: Vec<RoleModuleOut>,
    /// Every other live machine whose address is known, with its
    /// certificate's names: the modules' `hosts.yml` (ruling 106).
    machines: Vec<super::role_values::HostOut>,
    /// What this answer stands for, as `GET /internal/machines/role-state`
    /// says it: the machine reports it back once it runs it.
    revision: String,
    /// Every installed module, by name. A module the machine runs that
    /// `modules` leaves out is stopped and removed only when this names it
    /// not (removed from the installation) or names it outside `withheld`
    /// (its role no longer declared); a qd-node given neither keeps it.
    installed: Vec<String>,
    /// Installed modules that declare the role but whose role the update
    /// agent could not tell: the machine keeps what it runs of them.
    withheld: Vec<String>,
}

/// A module of the machine's role: its version, the role's services and
/// its files, which the machine puts under `<module>/`.
#[derive(Serialize, ToSchema)]
pub struct RoleModuleOut {
    name: String,
    version: String,
    services: Vec<String>,
    files: Vec<RoleFileOut>,
    /// The role's `IMAGE_*` values and the installation's values for it
    /// (`QD_CORE_NAME`, `QD_LAKE_*`, …; a lake role's root keys), for its
    /// `compose.yml`.
    env: std::collections::BTreeMap<String, String>,
    /// The secrets the role declares, by name: only here, over mTLS.
    secrets: std::collections::BTreeMap<String, String>,
    /// The uid the module's containers run as: the owner of the role's
    /// secrets and of its copy of the machine's certificate on the machine
    /// (quality-sdk decision 0013, ruling C1); 0 when the agent told none.
    uid: u32,
}

/// A file of a module's role.
#[derive(Debug, Serialize, ToSchema)]
pub struct RoleFileOut {
    /// Relative to the module's folder.
    path: String,
    /// The SHA-256 of its content, lowercase hex.
    sha256: String,
    /// Its content, standard base64.
    content_base64: String,
    /// Whether the machine writes it executable (0755, else 0644): its mode
    /// in the package as the update agent told it, or, from an agent that
    /// did not, whether it starts with `#!`.
    executable: bool,
}

impl std::fmt::Debug for RegistryOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegistryOut")
            .field("host", &self.host)
            .field("images", &self.images)
            .finish_non_exhaustive()
    }
}

/// `GET /internal/machines/registry`: the pull token for a machine of a
/// role an installed module declares.
#[utoipa::path(
    get,
    path = "/internal/machines/registry",
    responses(
        (status = 200, description = "The token and the role's images", body = RegistryOut),
        (status = 401, description = "No client certificate"),
        (status = 403, description = "Not an approved machine's certificate in use, or no installed module declares its role; `reason` is `pending` for a machine still waiting for approval, which asks again soon"),
        (status = 503, description = "No token held, or it expired: ask again later; or the client certificate header is not trusted"),
    ),
    tag = "machines",
)]
async fn registry_handler(
    State(r): State<Registry>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    presented: Result<MachineCertificate, ClientCertificateError>,
) -> Response {
    let presented = match presented {
        Ok(presented) => presented,
        Err(refused) => return refused.into_response(),
    };
    let origin = origin(ip, &headers);
    let machine = match approved(&r, &presented, &origin).await {
        Ok(machine) => machine,
        Err((status, body)) => return (status, Json(body)).into_response(),
    };
    let grant = r.updates.registry_grant(machine.role.as_str()).await;
    let outcome = match &grant {
        Ok(_) => RegistryOutcome::Granted,
        Err(GrantRefusal::NoSuchRole) => RegistryOutcome::NoSuchRole,
        Err(GrantRefusal::NoToken) => RegistryOutcome::NoToken,
        Err(GrantRefusal::Unavailable(e)) => {
            tracing::error!("registry: the installed modules: {e}");
            return refusal(
                StatusCode::SERVICE_UNAVAILABLE,
                texts::tr!("api.updater.unavailable"),
            );
        }
    };
    if let Err(e) = r.machines.registry_called(&machine, outcome, &origin).await {
        tracing::error!("registry: the call could not be audited: {e:?}");
        return refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            texts::tr!("api.updater.unavailable"),
        );
    }
    match grant {
        Ok(grant) => match role_extras(&r, &machine, &origin).await {
            Ok((values, machines)) => {
                let out = RegistryOut {
                    host: grant.token.host,
                    username: grant.token.username,
                    password: grant.token.password,
                    expires_at: grant.token.expires_at.to_rfc3339(),
                    images: grant.images,
                    revision: application::machine_revision(&grant.revision, &values),
                    modules: grant
                        .modules
                        .into_iter()
                        .map(|m| module_out(m, &values))
                        .collect(),
                    machines,
                    installed: grant.installed,
                    withheld: grant.withheld,
                };
                ([(header::CACHE_CONTROL, "no-store")], Json(out)).into_response()
            }
            Err(e) => {
                tracing::error!("registry: the role's values: {e}");
                refusal(
                    StatusCode::SERVICE_UNAVAILABLE,
                    texts::tr!("api.updater.unavailable"),
                )
            }
        },
        Err(GrantRefusal::NoSuchRole) => refusal(
            StatusCode::FORBIDDEN,
            texts::tr!("api.machines.registryNoRole"),
        ),
        Err(_) => refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            texts::tr!("api.machines.registryNoToken"),
        ),
    }
}

/// The approved machine of `presented`, or the status and body that
/// refuse it.
async fn approved(
    r: &Registry,
    presented: &MachineCertificate,
    origin: &application::Origin,
) -> Result<auth_gateway::Machine, (StatusCode, serde_json::Value)> {
    let refused = || texts::tr!("api.machines.registryRefused");
    match r.machines.registry_caller(presented, origin).await {
        Ok(RegistryCaller::Approved(machine)) => Ok(*machine),
        Ok(RegistryCaller::Pending) => Err((
            StatusCode::FORBIDDEN,
            json!({ "error": refused(), "reason": PENDING }),
        )),
        Ok(RegistryCaller::Refused) => Err((StatusCode::FORBIDDEN, json!({ "error": refused() }))),
        Err(e) => {
            tracing::error!("registry: the machine of a certificate: {e:?}");
            let why = texts::tr!("api.updater.unavailable");
            Err((StatusCode::SERVICE_UNAVAILABLE, json!({ "error": why })))
        }
    }
}

impl std::fmt::Debug for RoleModuleOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoleModuleOut")
            .field("name", &self.name)
            .field("secrets", &self.secrets.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

/// The values every module of the machine's role gets, its lake's root
/// keys for a lake role, and the other machines it resolves.
async fn role_extras(
    r: &Registry,
    machine: &auth_gateway::Machine,
    origin: &application::Origin,
) -> Result<
    (
        std::collections::BTreeMap<String, String>,
        Vec<super::role_values::HostOut>,
    ),
    String,
> {
    let all = r.machines.list().await.map_err(|e| format!("{e:?}"))?;
    let lake = super::role_values::LakeReach::now(&r.machines, &all)
        .await
        .map_err(|e| format!("{e:?}"))?;
    let mut values = super::role_values::values(&r.settings, machine, &all, &lake);
    if matches!(
        machine.role,
        auth_gateway::MachineRole::Lake | auth_gateway::MachineRole::LakeReplica
    ) {
        let layout = r
            .machines
            .lake_layout(&all)
            .await
            .map_err(|e| format!("{e:?}"))?;
        values.extend(MachinesService::lake_pool_values(machine, &layout));
    }
    let keys = r.machines.machine_root_keys(machine, origin).await;
    if let Some(keys) = keys.map_err(|e| format!("{e:?}"))? {
        values.insert("RUSTFS_ACCESS_KEY".into(), keys.access_key);
        values.insert("RUSTFS_SECRET_KEY".into(), keys.secret_key);
    }
    Ok((values, super::role_values::hosts(machine, &all, &lake)))
}

fn module_out(
    m: application::RoleModule,
    values: &std::collections::BTreeMap<String, String>,
) -> RoleModuleOut {
    let mut env = m.env;
    env.extend(values.iter().map(|(k, v)| (k.clone(), v.clone())));
    RoleModuleOut {
        env,
        secrets: m.secrets.0,
        uid: m.uid.unwrap_or(0),
        name: m.name,
        version: m.version,
        services: m.services,
        files: m
            .files
            .into_iter()
            .map(|f| RoleFileOut {
                executable: f.is_executable(),
                path: f.path,
                sha256: f.sha256,
                content_base64: f.content_base64,
            })
            .collect(),
    }
}

fn refusal(status: StatusCode, why: String) -> Response {
    (status, Json(json!({ "error": why }))).into_response()
}
