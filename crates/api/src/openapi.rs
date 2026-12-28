//! The OpenAPI document for the JSON API (bead authapp-a05b92).
//!
//! Derived from the handlers' `#[utoipa::path]` annotations and the
//! request/response types' `#[derive(ToSchema)]` — there is no hand-maintained
//! duplicate of the contract. The `server openapi` subcommand serializes
//! [`ApiDoc`] to JSON, and the monorepo generates the TypeScript client from
//! that spec, so front and back share one source of truth.
//!
//! The spec covers the JSON API a typed client consumes (auth, audit, health,
//! machines). The OAuth endpoints are browser redirects, not a typed-client
//! surface, and are left out. The feature modules' routes for people are not the API's:
//! each module describes its own (`contracts::Module::openapi`) and `server`
//! merges them into [`ApiDoc::document`] before writing it.

use utoipa::OpenApi;

/// The API's OpenAPI 3.1 document.
#[derive(Debug, OpenApi)]
#[openapi(
    info(
        title = "knime-orchestador API",
        description = "The JSON API the admin frontend consumes.",
        version = "0.1.0",
    ),
    paths(
        crate::liveness_handler,
        crate::readiness_handler,
        crate::auth::login_handler,
        crate::session::me_handler,
        crate::session::session_status_handler,
        crate::session::locale_handler,
        crate::captcha::captcha_handler,
        crate::session::logout_handler,
        crate::drafts::put_draft,
        crate::drafts::get_draft,
        crate::drafts::delete_draft,
        crate::notifications::list,
        crate::notifications::read_one,
        crate::notifications::read_all,
        crate::notifications::dismiss,
        crate::notifications_stream::stream,
        crate::oauth::providers_handler,
        crate::users::list_handler,
        crate::users::create_handler,
        crate::users::resend_handler,
        crate::users::update_handler,
        crate::users::delete_handler,
        crate::oauth::identities_handler,
        crate::oauth::unlink_handler,
        crate::password_reset::request_handler,
        crate::password_reset::check_handler,
        crate::password_reset::confirm_handler,
        crate::audit::list_events,
        crate::machines::list_machines_handler,
        crate::machines::metrics::metrics_handler,
        crate::machines::issue_token_handler,
        crate::machines::lifecycle::approve_handler,
        crate::machines::lifecycle::drain_handler,
        crate::machines::lifecycle::retire_handler,
        crate::machines::lake_replica::replica_state_handler,
        crate::machines::lake_main::main_state_handler,
        crate::machines::lake_pools::pools_handler,
        crate::machines::lake_pools::decommission_handler,
        crate::machines::lake_pools::cancel_handler,
        crate::machines::lake_pools::remove_handler,
        crate::machines::lake_data::data_buckets_handler,
        crate::machines::lake_data::mark_data_bucket_handler,
        crate::machines::lake_data::unmark_data_bucket_handler,
        crate::machines::lake_data::mark_layers_handler,
        crate::machines::lake_move::move_handler,
        crate::machines::lake_move::start_move_handler,
        crate::machines::lake_move::abort_move_handler,
        crate::machines::lake_move::rebalance_handler,
        crate::machines::lake_move::rebalance_start_handler,
        crate::machines::lake_move::rebalance_stop_handler,
        crate::machines::lake_drbd::lake_drbd_handler,
        crate::machines::lake_drbd::lake_drbd_address_handler,
        crate::machines::lake_drbd::lake_drbd_evict_handler,
        crate::machines::lake_drbd::lake_drbd_remove_handler,
        crate::machines::lake_replication::replication_handler,
        crate::machines::join::join_handler,
        crate::machines::install::join_script_handler,
        crate::machines::install::node_agent_handler,
        crate::machines::install::install_lake_tool_handler,
        crate::machines::install::lake_kit_handler,
        crate::machines::install::install_ca_handler,
        crate::machines::renew::renew_handler,
        crate::machines::recover::nonce_handler,
        crate::machines::recover::recover_handler,
        crate::machines::registry::registry_handler,
        crate::machines::join_roles::join_roles_handler,
        crate::machines::lake::lake_check_handler,
        crate::machines::alerts::alerts_handler,
    ),
    components(schemas(
        crate::error::ErrorResponse,
        crate::auth::LoginBody,
        crate::auth::LoginOk,
        crate::session::MeOut,
        crate::session::SessionStatusOut,
        crate::session::LocaleIn,
        crate::drafts::DraftIn,
        crate::drafts::DraftOut,
        crate::notifications::NotificationsOut,
        crate::notifications::NotificationOut,
        crate::notifications::TextsOut,
        crate::notifications::ProgressOut,
        crate::notifications::FactOut,
        crate::notifications::PersonalOut,
        crate::captcha::CaptchaOut,
        crate::oauth::ProvidersOut,
        crate::users::UsersOut,
        crate::users::UserOut,
        crate::users::CreateUserIn,
        crate::users::CreatedUserOut,
        crate::users::UpdateUserIn,
        crate::oauth::IdentitiesOut,
        crate::oauth::IdentityOut,
        crate::password_reset::ResetRequestBody,
        crate::password_reset::ResetRequestOut,
        crate::password_reset::ResetCheckBody,
        crate::password_reset::ResetCheckOut,
        crate::password_reset::PasswordPolicyOut,
        crate::password_reset::ResetConfirmBody,
        crate::audit::EventOut,
        crate::machines::MachineOut,
        crate::machines::MachinesOut,
        crate::machines::metrics::MachineMetricsOut,
        crate::machines::metrics::MachineSeriesOut,
        crate::machines::metrics::LabelledLineOut,
        crate::machines::JoinTokenIn,
        crate::machines::JoinTokenOut,
        crate::machines::lake_replica::ReplicaStateOut,
        crate::machines::lake_main::MainLakeStateOut,
        crate::machines::lake_pools::LakePoolsOut,
        crate::machines::lake_pools::LakePoolStateOut,
        crate::machines::lake_pools::LakePoolLiveOut,
        crate::machines::lake_data::DataBucketsOut,
        crate::machines::lake_data::DataBucketOut,
        crate::machines::lake_data::DataReaderOut,
        crate::machines::lake_data::LifecycleRuleOut,
        crate::machines::lake_data::MarkDataBucket,
        crate::machines::lake_move::LakeMoveOut,
        crate::machines::lake_move::LakeLeavingOut,
        crate::machines::lake_move::LakeMoveStateOut,
        crate::machines::lake_move::LakeMoveIn,
        crate::machines::lake_move::LakeRebalanceOut,
        crate::machines::lake_move::LakeRebalancePoolOut,
        crate::machines::lake_drbd::LakeDrbdOut,
        crate::machines::lake_drbd::LakeDrbdNodeOut,
        crate::machines::lake_drbd::LakeAddressIn,
        crate::machines::lake_replication::ReplicationOut,
        crate::machines::lake_replication::WarehouseReplicationOut,
        crate::machines::install::JoinCommandOut,
        crate::machines::join::JoinIn,
        crate::machines::join::JoinOut,
        crate::machines::renew::RenewIn,
        crate::machines::renew::RenewOut,
        crate::machines::recover::NonceOut,
        crate::machines::recover::RecoverIn,
        crate::machines::registry::RegistryOut,
        crate::machines::join_roles::JoinRolesOut,
        crate::machines::registry::RoleModuleOut,
        crate::machines::registry::RoleFileOut,
        crate::machines::role_backups::PendingRoleBackupsOut,
        crate::machines::role_backups::RoleBackupOut,
        crate::machines::role_backups::RoleVolumeOut,
        crate::machines::alerts::GrafanaDeliveryIn,
        crate::machines::alerts::GrafanaAlertIn,
        crate::machines::alerts::AlertsOut,
    )),
    tags(
        (name = "auth", description = "Sign-in, session, and identity"),
        (name = "drafts", description = "The signed-in person's unsaved form drafts"),
        (name = "notifications", description = "The signed-in person's notifications and their live stream"),
        (name = "audit", description = "Authentication audit trail"),
        (name = "health", description = "Readiness probe"),
        (name = "machines", description = "The installation's machines and how they join"),
    ),
)]
pub struct ApiDoc;

impl ApiDoc {
    /// The document, for the compositor to merge the modules' routes into
    /// (`contracts::ModuleRegistry::openapi`).
    pub fn document() -> utoipa::openapi::OpenApi {
        <Self as OpenApi>::openapi()
    }

    /// The spec as pretty-printed JSON — what `server openapi` writes and the
    /// client generator reads.
    pub fn to_pretty_json() -> String {
        <Self as OpenApi>::openapi()
            .to_pretty_json()
            .expect("serializing the OpenAPI document cannot fail")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spec_lists_every_documented_path() {
        let json = ApiDoc::to_pretty_json();
        for path in [
            "/health",
            "/ready",
            "/auth/login",
            "/auth/me",
            "/auth/session",
            "/auth/logout",
            "/drafts/{key}",
            "/notifications",
            "/notifications/stream",
            "/notifications/read-all",
            "/notifications/{id}/read",
            "/notifications/{id}/dismiss",
            "/auth/oauth/providers",
            "/auth/me/identities",
            "/users",
            "/users/{id}",
            "/users/{id}/activation",
            "/auth/me/identities/{provider}/{subject}",
            "/audit/events",
            "/machines",
            "/machines/join-tokens",
            "/machines/{id}/approve",
            "/machines/{id}/drain",
            "/machines/{id}/retire",
            "/install/join",
            "/install/join.sh",
            "/install/ca.crt",
            "/internal/machines/renew",
        ] {
            assert!(json.contains(path), "spec is missing {path}");
        }
        // A schema the client's types come from.
        assert!(json.contains("LoginOk"));
        assert!(json.contains("MachinesOut"));
    }

    /// The client generator keys each operation by its id, so two operations
    /// with one id give the client a duplicate type and one wrong response.
    #[test]
    fn every_operation_has_its_own_id() {
        let spec: serde_json::Value =
            serde_json::from_str(&ApiDoc::to_pretty_json()).expect("the spec is JSON");
        let mut seen = std::collections::BTreeMap::new();
        for (path, item) in spec["paths"].as_object().expect("the spec has paths") {
            for (method, operation) in item.as_object().expect("a path item is an object") {
                let Some(id) = operation["operationId"].as_str() else {
                    continue;
                };
                let here = format!("{method} {path}");
                if let Some(first) = seen.insert(id.to_owned(), here.clone()) {
                    panic!("operationId {id} is used by {first} and {here}");
                }
            }
        }
        assert!(seen.contains_key("list_machines_handler"));
    }
}
