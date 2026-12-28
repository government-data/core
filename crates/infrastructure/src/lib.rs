//! Infrastructure layer — adapters that implement domain ports.
//!
//! Depends on `domain` (for the port contracts) and on external drivers
//! (`sqlx` for Postgres). It never depends on `application` or `api`:
//! dependencies point inward, toward the domain.

use async_trait::async_trait;
use domain::{Health, HealthCheck, Readiness};

pub mod admin_recovery;
pub mod admin_repo;
pub mod audit_chain_repo;
pub mod audit_repo;
pub mod auth_config;
pub mod ca;
pub mod clock;
pub mod db;
pub mod directory_accounts;
pub mod drafts_repo;
pub mod event_schemas;
pub mod health;
pub mod lake_admin_client;
pub mod lake_admins;
pub mod lake_catalog;
mod lake_catalog_listing;
pub mod lake_http;
pub mod lake_issuer;
pub mod lake_objects;
pub mod lake_policies;
pub mod lake_sts;
pub mod ldap;
pub mod machines;
pub mod mail;
pub mod mimir_series;
pub mod module_drain;
pub mod module_events_repo;
pub mod module_migrations;
pub mod module_removal;
pub mod notifications_repo;
pub mod oauth_http;
pub mod oauth_provider;
pub mod oauth_repos;
pub mod oauth_secrets;
pub mod oidc;
mod oidc_cli;
mod oidc_clients;
pub mod oidc_es256;
mod oidc_module_clients;
pub mod password;
pub mod password_reset_repo;
pub mod permission_notices;
pub mod platform_repo;
pub mod rustfs_sts;
pub mod secret_box;
pub mod service_account_setup;
pub mod service_tokens;
pub mod session_repo;
pub mod settings_repo;
pub mod standard_lake;
pub mod tokens;
pub mod turnstile;
pub mod updates_repo;

pub use admin_repo::{PgAdminRepository, PgIpLockoutStore};
pub use audit_chain_repo::PgAuditChain;
pub use audit_repo::PgAuditRepository;
pub use clock::SystemClock;
pub use db::{connect, run_migrations, PgConfig, PgPool, MIGRATOR};
pub use directory_accounts::PgDirectoryAccounts;
pub use drafts_repo::PgDraftStore;
pub use health::PgHealthCheck;
pub use ldap::{ldap_admin_groups_from_env, LdapAuthenticator, LdapConfig};
pub use machines::{
    EmbeddedInstallFiles, PgLakeDataBuckets, PgLakeDrbd, PgLakeLayers, PgLakeMoves, PgLakeRootKeys,
    PgMachineAlerts, PgMachineSessions, PgMachines, PgPoolPlans, PgReplicationState,
    RingJoinTokenMint,
};
pub use mail::{GraphConfig, GraphMailer, OutboundMailer, SmtpConfig, SmtpMailer, SmtpTls};
pub use notifications_repo::PgNotifications;
pub use oauth_http::{HttpClient, ReqwestHttpClient};
pub use oauth_provider::{discover_oidc, DiscoveryError, OidcConfig, OidcProvider};
pub use oauth_repos::{PgOAuthIdentityRepository, PgPendingAuthStore};
pub use oauth_secrets::OAuthSecrets;
pub use password::{Argon2Hasher, Argon2Params};
pub use password_reset_repo::PgPasswordResetStore;
pub use platform_repo::PgPlatformRepository;
pub use secret_box::{KeySource, SecretBox};
pub use service_tokens::{PgServiceTokens, ServiceTokenMint};
pub use session_repo::PgSessionRepository;
pub use settings_repo::{PgSettingsStore, SettingsRow};
pub use tokens::{ResetTokenAdapter, SecureRandomTokens};
pub use updates_repo::{HistoryRecord, MaintenanceRow, PgMaintenanceStore};

/// A trivial [`HealthCheck`] adapter that always reports the service ready.
///
/// A null adapter for tests and for delivery paths with no database dependency;
/// production wiring uses [`PgHealthCheck`], which probes the live pool.
#[derive(Debug, Default, Clone, Copy)]
pub struct AlwaysReady;

#[async_trait]
impl HealthCheck for AlwaysReady {
    async fn check(&self) -> Health {
        Health {
            readiness: Readiness::Ready,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn always_ready_reports_ready() {
        assert_eq!(AlwaysReady.check().await.readiness, Readiness::Ready);
    }
}
