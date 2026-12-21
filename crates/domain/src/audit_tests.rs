//! The audit model's tests, beside it to keep `audit.rs` short (decision
//! 0034).

use super::*;

#[test]
fn event_type_round_trips_through_its_string_form() {
    for event_type in [
        AuditEventType::LoginSucceeded,
        AuditEventType::LoginFailed,
        AuditEventType::LockedOut,
        AuditEventType::LoggedOut,
        AuditEventType::PasswordResetRequested,
        AuditEventType::PasswordResetCompleted,
        AuditEventType::OAuthLinked,
        AuditEventType::OAuthUnlinked,
        AuditEventType::UserCreated,
        AuditEventType::ActivationSent,
        AuditEventType::UserDeleted,
        AuditEventType::UserUpdated,
        AuditEventType::ResourceCreated,
        AuditEventType::ResourceChanged,
        AuditEventType::SecretsChanged,
        AuditEventType::ResourceDeleted,
        AuditEventType::RunStarted,
        AuditEventType::DraftApproved,
        AuditEventType::CredentialsIssued,
        AuditEventType::RecordsViewed,
        AuditEventType::JoinTokenIssued,
        AuditEventType::JoinTokenUsed,
        AuditEventType::JoinTokenRefused,
        AuditEventType::MachineApproved,
        AuditEventType::MachineDraining,
        AuditEventType::MachineRetired,
        AuditEventType::MachineSessionsEnded,
        AuditEventType::CertificateIssued,
        AuditEventType::CertificateRefused,
        AuditEventType::TrinoHeld,
        AuditEventType::TrinoReleased,
        AuditEventType::DoltHeld,
        AuditEventType::DoltReleased,
        AuditEventType::UpdateRequested,
        AuditEventType::ModuleAdded,
        AuditEventType::ModuleRemoved,
        AuditEventType::ModulePurgeStarted,
        AuditEventType::ModulePurged,
        AuditEventType::ModuleSecretsRotated,
        AuditEventType::ModuleClientRegistered,
        AuditEventType::ModuleClientChanged,
        AuditEventType::ModuleClientDisabled,
        AuditEventType::ModuleClientDeleted,
        AuditEventType::ConfigurationReceived,
        AuditEventType::ConfigurationRefused,
        AuditEventType::ConfigurationLanded,
        AuditEventType::ConfigurationDashboards,
        AuditEventType::SilverRead,
        AuditEventType::ServiceAccountCreated,
        AuditEventType::ServiceAccountRotated,
        AuditEventType::ServiceAccountDisabled,
        AuditEventType::ServiceAccountEnabled,
        AuditEventType::ServiceAccountDeleted,
    ] {
        assert_eq!(
            AuditEventType::parse(event_type.as_str()).unwrap(),
            event_type
        );
    }
}

#[test]
fn the_retired_trino_events_still_parse() {
    // Stored rows of Trino's hold, which nothing writes since 0077.
    assert_eq!(
        AuditEventType::parse("trino_held").unwrap(),
        AuditEventType::TrinoHeld
    );
    assert_eq!(
        AuditEventType::parse("trino_released").unwrap(),
        AuditEventType::TrinoReleased
    );
}

#[test]
fn unknown_event_type_string_is_rejected() {
    assert!(matches!(
        AuditEventType::parse("not_a_real_event"),
        Err(AuditEventTypeError::Unknown(_))
    ));
}
