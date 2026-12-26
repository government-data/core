//! `server serve`: wire every layer and serve HTTP.
//!
//! 1. Load configuration from the environment.
//! 2. Register the feature modules.
//! 3. Connect the database pool and run migrations (startup schema check),
//!    then apply each module's own migrations.
//! 4. Initialize the modules.
//! 5. Build the services ([`serve_services`]) and the router: health,
//!    sign-in, the platform, settings, and each module's routes, behind the
//!    language layer.
//! 6. Start the HTTP server (and the internal routes, on their own port).
//!
//! [`serve_services`]: crate::serve_services

use std::net::SocketAddr;
use std::sync::Arc;

use api::internal::AdminAccessRoute;
use application::MachinesService;
use auth_gateway::AuthorizationServer;
use axum::Router;

use infrastructure::auth_config::AuthConfig;
use infrastructure::{PgAuditRepository, PgConfig};

use crate::config::{public_url_from_env, Config};
use crate::database::Database;
use crate::serve_services::{services, Services};
use crate::startup::oidc_provider;
use crate::{database, drain_wiring, init_tracing, machines_wiring};

type Failure = Box<dyn std::error::Error>;

/// Run the HTTP server (the default command).
pub(crate) async fn serve() -> Result<(), Failure> {
    init_tracing();

    // 1. Configuration from the environment.
    let config = Config::from_env()?;
    let auth = AuthConfig::from_env()?;
    let pg_config = PgConfig::from_env()?;

    // 2. Register the feature modules. Adding a feature is ONE line here; its
    // crate carries everything else (routes, migrations, init). Removing a
    // feature is the reverse and never touches another module.
    let modules = crate::modules::registry();

    // 3. The pool and the schema.
    let db = database::connect(&pg_config).await?;
    let pool = db.pool.clone();

    // Apply every module's migrations — isolated per module and ordered — on
    // PostgreSQL, refusing to start if one already applied has changed.
    let report = crate::modules::migrate(&modules, &pool).await?;
    tracing::info!(
        applied = report.applied.len(),
        already_present = report.skipped.len(),
        "module migrations complete"
    );

    // 4. Initialize the modules once their schema is in place.
    modules.init()?;

    // 5. The services and the routes.
    let services = services(&db, &auth).await?;
    let (app, updates, admin_access) = app(services, db, &config, &auth)?;

    crate::startup::internal_routes(updates, admin_access).await?;

    // 6. Serve. `into_make_service_with_connect_info` records each connection's
    // peer address so the login handler can fall back to it for per-IP lockout
    // when no forwarded header is present.
    let listener = tokio::net::TcpListener::bind(config.socket_addr()).await?;
    tracing::info!(addr = %listener.local_addr()?, "listening");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;

    Ok(())
}

/// The gateway as an OIDC provider (with OIDC_SIGNING_KEY): the
/// applications registered with `server oidc-client` let their users in
/// with this installation's accounts.
/// The update agent's own calls, with its certificate: its protocol
/// (decision 0003), the alerts' mail Settings → Mail gives it (core decision
/// 0072), the registry's pull token for the clusters' machines (quality-sdk
/// 0013) and a module's OIDC clients (quality-sdk 0009).
fn agent_routes(
    machines: &MachinesService,
    updates: &application::UpdatesService,
    certificates: &auth_gateway::http::client_cert::ClientCertificates,
    settings: &application::SettingsService,
    provider: &Option<AuthorizationServer>,
) -> Router {
    Router::new()
        .merge(api::updater_v1::routes(
            updates.clone(),
            machines.clone(),
            certificates.clone(),
        ))
        .merge(api::updater_v1_mail::routes(
            machines.clone(),
            certificates.clone(),
            settings.clone(),
        ))
        .merge(api::machines::registry::routes(
            machines.clone(),
            updates.clone(),
            certificates.clone(),
            api::machines::role_values::RoleSettings::from_env(application::lake::WAREHOUSE)
                .with_oidc_issuer(provider.as_ref().map(|p| p.issuer().to_string())),
        ))
        .merge(api::updater_v1_clients::routes(
            provider.clone(),
            public_url_from_env(),
            updates.clone(),
            machines.clone(),
            certificates.clone(),
        ))
}

fn provider(
    db: &Database,
    admins: Arc<dyn auth_gateway::AdminRepository>,
    platform: &application::PlatformService,
) -> Result<Option<AuthorizationServer>, Failure> {
    let oidc_issuer = format!("{}/api", public_url_from_env().trim_end_matches('/'));
    Ok(
        infrastructure::oidc::provider_from_env(&db.pool, admins, &oidc_issuer)?
            // A module client's role claim, from the actions each person
            // holds (quality-sdk decision 0009).
            .map(|p| {
                p.with_actions(api::iam::action_holder(platform.clone()))
                    // Each token exchanged is recorded before it is given
                    // (decision 0089).
                    .with_audit(Arc::new(PgAuditRepository::new(db.pool.clone())))
            }),
    )
}

/// The routes, the updates and the administrator's entry.
type App = (
    Router,
    application::UpdatesService,
    Option<AdminAccessRoute>,
);

/// The machines and the updates writing to the bell (decision 0113): the
/// lake's work, and a module's removal. The lake's round starts here.
fn with_bell(
    db: &Database,
    secret_box: &infrastructure::SecretBox,
    updates: application::UpdatesService,
    modules: &contracts::ModuleRegistry,
) -> Result<(MachinesService, application::UpdatesService), Failure> {
    let bell: Arc<dyn domain::notifications::NotificationStore> =
        Arc::new(infrastructure::PgNotifications::new(db.pool.clone()));
    let machines =
        machines_wiring::service(&db.pool, secret_box.clone())?.with_notifications(bell.clone());
    crate::notifications_wiring::spawn_lake_notices(machines.clone());
    // What the update agent waits for, and whether a module may be removed.
    let updates = drain_wiring::with_module_checks(updates, modules)?.with_notifications(bell);
    Ok((machines, updates))
}

/// The routes on the services, and what the internal routes need: the
/// updates and the administrator's entry.
fn app(
    services: Services,
    db: Database,
    config: &Config,
    auth: &AuthConfig,
) -> Result<App, Failure> {
    let Services {
        health,
        admins,
        login,
        secret_box,
        platform,
        updates,
        sessions,
        audit,
        oauth,
        settings,
        captcha,
        password_reset,
        admin_access,
    } = services;
    let provider = provider(&db, admins.clone(), &platform)?;
    let settings_for_agent = settings.clone();
    let certificates = machines_wiring::client_certificates_from_env()?;
    let oidc = oidc_provider(provider.clone(), sessions.clone(), certificates.clone());
    // Who the session is, for every route that requires a capability: the
    // feature modules' too (theirs are merged outside `api::router`).
    let resolver = api::iam::resolver(platform.clone());
    let modules = crate::modules::registry();
    let (machines, updates) = with_bell(&db, &secret_box, updates, &modules)?;
    // The machines: Settings → Machines, the install routes and the
    // route they join with (the login's limit).
    let machine_routes =
        machines_wiring::routes(machines.clone(), sessions.clone(), provider.clone(), auth)?;
    let module_users = crate::callers::user_routes(
        &modules,
        sessions.clone(),
        Arc::new(PgAuditRepository::new(db.pool.clone())),
    );
    // What a module asks the core besides its events (decision 0107).
    let for_modules = module_routes(
        &db,
        provider.clone(),
        &updates,
        &admins,
        &password_reset.0,
        &secret_box,
        &platform,
    )?;
    // The roles Settings → Machines offers (R3 of 2026-11-29).
    let join_roles = api::machines::join_roles::routes(updates.clone(), sessions.clone());
    // The people's form drafts (kept across a session's end).
    let drafts = auth_gateway::http::drafts::routes(
        Arc::new(infrastructure::PgDraftStore::new(db.pool.clone())),
        sessions.clone(),
    );
    // The people's notifications and the modules' writes (decision 0113).
    let notifications = crate::notifications_wiring::routes(
        crate::notifications_wiring::service(&db.pool, updates.clone()),
        sessions.clone(),
        provider.clone(),
        updates.clone(),
    );
    let app = modules
        .router(api::router(
            health,
            login,
            sessions,
            audit,
            admins,
            oauth,
            platform.clone(),
            Some(settings),
            Some(password_reset),
            None,
            config.cors_allowed_origins(),
            auth.sign_in_limits(),
        ))
        .merge(module_users)
        .merge(machine_routes)
        .merge(join_roles)
        .merge(drafts)
        .merge(notifications)
        .merge(for_modules)
        .merge(agent_routes(
            &machines,
            &updates,
            &certificates,
            &settings_for_agent,
            &provider,
        ))
        // What a module asks the core with its machine client (quality-sdk
        // 0002, 0015), the live machines (0011) and the events (0017).
        .merge(crate::events_wiring::module_routes(
            provider.clone(),
            updates.clone(),
            machines.clone(),
            &db.pool,
        ))
        // A module's purge and the agent's own audit (quality-sdk 0009).
        .merge(api::updater_v1_purge::routes(
            provider,
            platform,
            updates.clone(),
            machines.clone(),
            certificates.clone(),
        ));
    let app = app.layer(axum::Extension(resolver));
    // The installed modules' menu entries, for the avatar's apps menu.
    let app = app.layer(axum::Extension(api::settings::InstalledModules(
        updates.clone(),
    )));
    Ok((
        layered(app, db, oidc, captcha, machines, updates.clone()),
        updates,
        admin_access,
    ))
}

/// What a module asks the core besides its events (decision 0107): the
/// platform, accounts, mail and audit (`api::module_v1`), the lake
/// (`api::lake_v1`) and its jobs' Trino tokens.
fn module_routes(
    db: &Database,
    provider: Option<AuthorizationServer>,
    updates: &application::UpdatesService,
    admins: &Arc<dyn auth_gateway::AdminRepository>,
    resets: &auth_gateway::PasswordResetService,
    secret_box: &infrastructure::SecretBox,
    platform: &application::PlatformService,
) -> Result<Router, Failure> {
    let module_v1 = api::module_v1::routes(api::module_v1::ModuleServices {
        provider: provider.clone(),
        updates: updates.clone(),
        admins: admins.clone(),
        platform: Arc::new(infrastructure::PgPlatformRepository::new(db.pool.clone())),
        resets: resets.clone(),
        audit: Arc::new(PgAuditRepository::new(db.pool.clone())),
        grantees: Arc::new(application::platform::PlatformGrantees::new(
            admins.clone(),
            platform.clone(),
        )),
        link_base: public_url_from_env(),
    });
    let layers = Arc::new(infrastructure::PgLakeLayers::new(
        db.pool.clone(),
        secret_box.clone(),
    ));
    let (lake, admins) = match crate::lake_wiring::standard_lake_and_admin(&db.pool, secret_box)? {
        Some((lake, admins)) => (Some(lake), Some(admins)),
        None => (None, None),
    };
    let internal = std::env::var("INTERNAL_DOMAIN").unwrap_or_else(|_| "internal.localhost".into());
    Ok(module_v1
        .merge(api::lake_v1_events::routes(
            provider.clone(),
            admins,
            Some(Arc::new(infrastructure::PgLakeDataBuckets::new(
                db.pool.clone(),
            ))),
            &internal,
        ))
        .merge(api::lake_v1::routes_with_layers(
            provider.clone(),
            lake,
            Some(Arc::new(infrastructure::PgLakeMoves::new(db.pool.clone()))),
            Some(Arc::new(infrastructure::PgLakeDataBuckets::new(
                db.pool.clone(),
            ))),
            Some(layers),
        ))
        .merge(crate::trino_tokens::routes(provider, &db.pool)))
}

/// The layers around every route, modules included.
fn layered(
    app: Router,
    db: Database,
    oidc: Option<Router>,
    captcha: api::captcha::Captcha,
    machines: MachinesService,
    updates: application::UpdatesService,
) -> Router {
    // This installation's applications, for the avatar's «Aplicaciones».
    let app = app.layer(axum::Extension(api::settings::LocalApps(Arc::new(
        infrastructure::oidc::PgOidcClients::new(db.pool.clone()),
    ))));
    let app = match oidc {
        Some(provider) => app.merge(provider),
        None => app,
    };
    // The captcha of the public routes that send mail or sign in.
    let app = app.layer(axum::Extension(captcha));
    // The language of each request's messages (Accept-Language).
    let app = app.layer(axum::middleware::from_fn(api::language::per_request));
    // Each request counted by its route's template, and its metrics port
    // (decision 0071), with the approved machines' gauge (0072).
    let metrics = crate::metrics_wiring::start(machines, updates);
    let app = app.layer(axum::middleware::from_fn_with_state(
        metrics,
        http_kit::metrics::track,
    ));
    // Outside it, every request's id and span: the modules' routes too,
    // merged after `api::router` put its own (which then only passes on).
    app.layer(axum::middleware::from_fn(
        http_kit::telemetry::request_context,
    ))
}
