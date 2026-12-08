//! `updater/v1`'s read of the alerts' mail for a module that mails alerts
//! itself (core decision 0072, points 8 and 9, as amended on 2026-12-08:
//! the agent keeps it in step with Settings → Mail instead of an installer
//! copying it once), on the internal entry point, for the update agent's
//! certificate alone, as the rest of [`crate::updater_v1`]:
//!
//! | Call                         | Does                                        |
//! | ---------------------------- | ------------------------------------------- |
//! | `GET /updater/v1/alert-mail` | `{"mail": {host, port, security, username, password, from_address, from_name, emails}}` |
//!
//! `mail` is `null` while the mail is off, goes through Microsoft Graph or
//! names no alert mailbox: the agent then turns the module's mail off. The
//! answer carries the SMTP password; it is never logged, and the agent
//! writes it to the module's secrets only.

use application::{MachinesService, SettingsService, SmtpSecurity};
use auth_gateway::http::client_cert::ClientCertificates;
use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::updater_v1::{require_updater, unavailable, Gate};

/// The call's path, as the API sees it.
pub const PATH: &str = "/updater/v1/alert-mail";

/// Mount the call.
pub fn routes(
    machines: MachinesService,
    certificates: ClientCertificates,
    settings: SettingsService,
) -> Router {
    Router::new()
        .route(PATH, get(alert_mail))
        .with_state(settings)
        .layer(axum::middleware::from_fn_with_state(
            Gate::new(machines, certificates),
            require_updater,
        ))
}

/// `GET /updater/v1/alert-mail`.
async fn alert_mail(State(settings): State<SettingsService>) -> Response {
    if let Err(e) = settings.ensure_loaded().await {
        tracing::warn!(error = %e, "updater/v1 alert-mail: the settings");
        return unavailable();
    }
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "mail": settings.alert_mail().map(|m| body(&m)) })),
    )
        .into_response()
}

/// The answer's `mail`.
fn body(m: &application::AlertMail) -> Value {
    json!({
        "host": m.host,
        "port": m.port,
        "security": match m.security {
            SmtpSecurity::None => "none",
            SmtpSecurity::Starttls => "starttls",
            SmtpSecurity::Tls => "tls",
        },
        "username": m.username,
        "password": m.password,
        "from_address": m.from_address,
        "from_name": m.from_name,
        "emails": m.emails,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_names_the_server_its_security_and_the_mailboxes() {
        let m = application::AlertMail {
            host: "smtp.example.org".into(),
            port: 587,
            security: SmtpSecurity::Starttls,
            username: "alerts".into(),
            password: "pw".into(),
            from_address: "alerts@example.org".into(),
            from_name: "Government Data".into(),
            emails: vec!["ops@example.org".into(), "it@example.org".into()],
        };
        assert_eq!(
            body(&m),
            json!({
                "host": "smtp.example.org", "port": 587, "security": "starttls",
                "username": "alerts", "password": "pw",
                "from_address": "alerts@example.org", "from_name": "Government Data",
                "emails": ["ops@example.org", "it@example.org"]
            })
        );
        assert!(!format!("{m:?}").contains("pw"), "never printed");
    }
}
