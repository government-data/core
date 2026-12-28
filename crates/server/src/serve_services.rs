//! `server serve`'s services: sign-in, the platform, updates, sessions,
//! OAuth, the system settings and password recovery, built on the pool
//! before any route is.

use std::sync::Arc;

use api::internal::AdminAccessRoute;
use api::oauth::OAuthRedirects;
use api::password_reset::ResetLinkBase;
use application::{
    EnvSettings, HealthService, PlatformService, SettingsService, SettingsTargets, UpdatesService,
};
use auth_gateway::{AuditService, OAuthLoginService, SessionService};
use auth_gateway::{LoginService, PasswordResetService};
use infrastructure::auth_config::AuthConfig;
use infrastructure::{
    Argon2Hasher, OAuthSecrets, PgAdminRepository, PgAuditRepository, PgDirectoryAccounts,
    PgHealthCheck, PgIpLockoutStore, PgOAuthIdentityRepository, PgPasswordResetStore,
    PgPendingAuthStore, PgPlatformRepository, PgPool, PgSessionRepository, PgSettingsStore,
    ReqwestHttpClient, ResetTokenAdapter, SecretBox, SecureRandomTokens, SystemClock,
};

use crate::config::{env_value, public_url_from_env, OAuthSettings};
use crate::database::Database;
use crate::{settings_wiring, updates_wiring};

/// Where the settings key lives when `SETTINGS_ENCRYPTION_KEY` is not set (a
/// volume; it is generated the first time).
const DEFAULT_SETTINGS_KEY_FILE: &str = "/var/lib/government-data/settings/settings.key";

type Failure = Box<dyn std::error::Error>;

/// What the routes are built from.
pub(crate) struct Services {
    pub(crate) health: HealthService,
    pub(crate) admins: Arc<dyn auth_gateway::AdminRepository>,
    pub(crate) login: LoginService,
    pub(crate) secret_box: SecretBox,
    pub(crate) platform: PlatformService,
    pub(crate) updates: UpdatesService,
    pub(crate) sessions: SessionService,
    pub(crate) audit: AuditService,
    pub(crate) oauth: Option<(OAuthLoginService, OAuthRedirects)>,
    pub(crate) settings: SettingsService,
    pub(crate) captcha: api::captcha::Captcha,
    pub(crate) password_reset: (PasswordResetService, ResetLinkBase),
    pub(crate) admin_access: Option<AdminAccessRoute>,
}

/// Where the settings key is read from: `SETTINGS_KEY_FILE`, or the default.
pub(crate) fn settings_key_file() -> String {
    env_value("SETTINGS_KEY_FILE").unwrap_or_else(|| DEFAULT_SETTINGS_KEY_FILE.into())
}

/// The services. The health probe reflects live database connectivity;
/// the login service verifies admin credentials with argon2id,
/// constant-time equalization, and progressive account/IP lockout.
pub(crate) async fn services(db: &Database, auth: &AuthConfig) -> Result<Services, Failure> {
    let pool = db.pool.clone();
    let health = HealthService::new(Arc::new(PgHealthCheck::new(pool.clone())));
    let admins: Arc<dyn auth_gateway::AdminRepository> =
        Arc::new(PgAdminRepository::new(pool.clone()));
    let platform_repo: Arc<dyn platform::PlatformRepository> =
        Arc::new(PgPlatformRepository::new(pool.clone()));
    let login = LoginService::new(
        admins.clone(),
        Arc::new(PgIpLockoutStore::new(pool.clone())),
        Arc::new(Argon2Hasher::new(auth.argon2)?),
        Arc::new(SystemClock),
        auth.lockout_policy,
    )
    .with_ip_policy(auth.ip_lockout_policy);

    // The key that seals the settings' secrets and the global secrets: `SETTINGS_ENCRYPTION_KEY` or, without it, the file in
    // `SETTINGS_KEY_FILE`.
    let secret_box = SecretBox::from_env_or_file(settings_key_file())?;

    let platform = platform(&pool, platform_repo.clone());
    // Update maintenance: while it lasts, no new work starts.
    let updates = UpdatesService::new(Arc::new(updates_wiring::Store(
        infrastructure::PgMaintenanceStore::new(pool.clone()),
    )))
    .with_event_schemas(Arc::new(infrastructure::event_schemas::JsonSchemas));
    let platform = platform.with_updates(updates.clone());
    let sessions = SessionService::new(
        Arc::new(PgSessionRepository::new(pool.clone())),
        Arc::new(SecureRandomTokens),
        Arc::new(SystemClock),
        auth.session_policy,
    )
    // Service accounts call the API with their token (ADR 0016).
    .with_service_tokens(Arc::new(infrastructure::PgServiceTokens::new(pool.clone())))
    // An explicit sign-out takes the person's form drafts with it.
    .with_sign_out(Arc::new(auth_gateway::http::drafts::ForgetDraftsAtSignOut(
        Arc::new(infrastructure::PgDraftStore::new(pool.clone())),
    )));
    let audit = AuditService::new(Arc::new(PgAuditRepository::new(pool.clone())));

    let (oauth_service, redirects, settings) =
        settings(&pool, auth, &secret_box, &login, Some(&sessions)).await?;
    let captcha = settings_wiring::captcha_from_env()?;
    // Every new version and how each attempt ended, emailed to the
    // administrators (the daemon reports it through the internal routes).
    let updates = updates.with_notices(
        settings.mailer(),
        Arc::new(application::PlatformAdmins(platform_repo)),
    );
    tracing::info!(
        ldap = settings.ldap().value.enabled,
        mail = settings.mail().value.enabled,
        oauth_providers = oauth_service.provider_ids().len(),
        key = ?secret_box.source(),
        "system settings applied"
    );
    // The security notices to each account (it was locked, a provider was
    // linked or unlinked) go out with the settings' mail.
    let login = login.with_mail(settings.mailer());
    let oauth_service = oauth_service.with_mail(settings.mailer());

    let (password_reset, reset_links, admin_access) =
        password_reset(&pool, &admins, auth, &settings, &audit)?;
    Ok(Services {
        health,
        admins,
        login,
        secret_box,
        platform,
        updates,
        sessions,
        audit,
        oauth: Some((oauth_service, redirects)),
        settings,
        captcha,
        password_reset: (password_reset, reset_links),
        admin_access,
    })
}

/// The platform: the actor and IAM, and updates.
fn platform(
    pool: &PgPool,
    platform_repo: Arc<dyn platform::PlatformRepository>,
) -> PlatformService {
    let platform =
        PlatformService::new(platform_repo).with_tokens(Arc::new(infrastructure::ServiceTokenMint));
    // When what someone can do changes (here, in another replica or directly
    // in the database), the Actor kept in memory stops being valid (ADR 0013).
    {
        let platform = platform.clone();
        infrastructure::permission_notices::spawn_listener(pool.clone(), move |_| {
            platform.invalidate_permissions()
        });
    }
    platform
}

/// OAuth and the system settings. The OAuth routes are always mounted (with
/// no providers they list none and answer `404`), so providers added in the
/// settings work at once. The generic OIDC adapter serves every provider off
/// one shared HTTP client. The settings (LDAP, mail, OAuth) are edited from
/// the UI and applied live; what was never stored takes `LDAP_*` /
/// `OAUTH_*` from the environment.
pub(crate) async fn settings(
    pool: &PgPool,
    auth: &AuthConfig,
    secret_box: &SecretBox,
    login: &LoginService,
    sessions: Option<&SessionService>,
) -> Result<(OAuthLoginService, OAuthRedirects, SettingsService), Failure> {
    let http: Arc<dyn infrastructure::HttpClient> = Arc::new(ReqwestHttpClient::new());
    let env_oauth = OAuthSettings::from_env()?;
    let (redirect_base, redirects) = OAuthSettings::redirects_from_env();
    let oauth_service = OAuthLoginService::new(
        Vec::new(),
        Arc::new(PgPendingAuthStore::new(pool.clone())),
        Arc::new(PgOAuthIdentityRepository::new(pool.clone())),
        Arc::new(PgAdminRepository::new(pool.clone())),
        Arc::new(OAuthSecrets),
        Arc::new(SystemClock),
        redirect_base,
    )
    // A pending invitation's first sign-in with a provider vouching for its
    // email activates it (as a directory sign-in takes it over).
    .with_hasher(Arc::new(Argon2Hasher::new(auth.argon2)?));
    let mut settings = SettingsService::new(
        Arc::new(settings_wiring::Store(PgSettingsStore::new(pool.clone()))),
        Arc::new(settings_wiring::Cipher(secret_box.clone())),
        Arc::new(settings_wiring::Connectors { http: http.clone() }),
        SettingsTargets {
            directory: login.directory_slot(),
            directory_accounts: Arc::new(PgDirectoryAccounts::new(pool.clone())),
            oauth: oauth_service.clone(),
        },
        EnvSettings {
            ldap: settings_wiring::ldap_from_env()?,
            oauth: env_oauth
                .as_ref()
                .and_then(|o| settings_wiring::oauth_from_env(&o.providers)),
            reset_link_minutes: auth.password_reset_ttl.as_secs() / 60,
        },
    )
    .with_key_source(match secret_box.source() {
        infrastructure::KeySource::Environment => "environment",
        infrastructure::KeySource::File => "file",
        infrastructure::KeySource::Generated => "generated",
    });
    // Settings → Platform changes how long sessions last, over the
    // environment's (or the defaults).
    if let Some(sessions) = sessions {
        settings = settings.with_sessions(sessions.policy_slot(), auth.session_policy);
    }
    settings.init().await?;
    // The serving process only (not a one-shot command).
    if sessions.is_some() {
        spawn_directory_recheck(login.directory_slot());
    }
    Ok((oauth_service, redirects, settings))
}

/// Every `DIRECTORY_RECHECK_SECS` (300 by default; 0 turns it off), the
/// directory accounts with an open session are checked against the
/// directory again ([`auth_gateway::DirectoryLogin::recheck`]): removing
/// someone from an admin group, or from every mapped group, or disabling
/// them in AD, reaches their sessions within that time.
fn spawn_directory_recheck(slot: auth_gateway::DirectorySlot) {
    let every = std::env::var("DIRECTORY_RECHECK_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(300);
    if every == 0 {
        tracing::info!("directory recheck off (DIRECTORY_RECHECK_SECS=0)");
        return;
    }
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(every));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        interval.tick().await;
        loop {
            interval.tick().await;
            let Some(directory) = slot.get() else {
                continue;
            };
            match directory.recheck().await {
                Ok(report) if report.signed_out + report.role_changed > 0 => tracing::info!(
                    checked = report.checked,
                    signed_out = report.signed_out,
                    role_changed = report.role_changed,
                    "directory recheck"
                ),
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "directory recheck stopped; nothing changed after the failure")
                }
            }
        }
    });
}

/// Password recovery: a link by email (the settings' mail) that expires
/// after `PASSWORD_RESET_TTL_MINUTES`, pointing to the configured public
/// address. With it, the administrator's entry from the server (internal
/// routes).
pub(crate) fn password_reset(
    pool: &PgPool,
    admins: &Arc<dyn auth_gateway::AdminRepository>,
    auth: &AuthConfig,
    settings: &SettingsService,
    audit: &AuditService,
) -> Result<
    (
        PasswordResetService,
        ResetLinkBase,
        Option<AdminAccessRoute>,
    ),
    Failure,
> {
    let password_reset = PasswordResetService::new(
        admins.clone(),
        Arc::new(PgPasswordResetStore::new(pool.clone())),
        Arc::new(ResetTokenAdapter),
        Arc::new(Argon2Hasher::new(auth.argon2)?),
        Arc::new(SystemClock),
        settings.mailer(),
        auth.password_policy,
        auth.password_reset_ttl,
    );
    let reset_links = ResetLinkBase::Fixed(public_url_from_env());
    let admin_access = Some(AdminAccessRoute {
        service: password_reset.clone(),
        audit: audit.clone(),
        link_base: public_url_from_env(),
    });
    Ok((password_reset, reset_links, admin_access))
}
