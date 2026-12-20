//! What a module asks the core besides `/v1/modules` and
//! `/v1/iam/effective` (decision 0107): what data quality took in process
//! before it left. Each call is a module's machine client's, for the
//! audience [`crate::platform_v1::AUDIENCE`]; the module is the one its
//! client was registered by, never one it names. No session, no CSRF.
//!
//! | Call | Does |
//! | ---- | ---- |
//! | `GET /v1/platform` | `{timezone}`: the platform's time zone (decision 0079) |
//! | `GET /v1/accounts` | `{accounts: [{id, email, pending}]}`: every account |
//! | `POST /v1/accounts/invitations` | `{email, policy}` → `{id}`: an invited account with one of the module's own managed policies |
//! | `POST /v1/accounts/{id}/activation` | `{next}` → `{url}`: a fresh activation link while it is pending, `null` once active |
//! | `GET /v1/mail` | `{configured}`: whether outgoing mail is |
//! | `POST /v1/mail` | `{to, subject, text, html}`, or `{to, subject, notice}` drawn as the core's notices are: sent to accounts' addresses only |
//! | `POST /v1/audit` | one entry of the module's in the core's audit log |
//! | `POST /v1/audit/silver-reads` | a person's read of silver an engine reported → `{recorded}` |
//! | `PUT /v1/labels` | `{en: {word: text}, es: {word: text}}`: the installation's words for the module's permissions' texts (quality decision 0112), only those its manifest declares |
//! | `POST /v1/iam/grantees` | `{action, resources}` → `{grantees: [{account, resources}]}`: who may do one of the module's actions on which of them |
//!
//! Refusals are `{"error": …}`; neither a token, an address nor a body is
//! logged.

use std::sync::Arc;
use std::time::SystemTime;

use application::UpdatesService;
use auth_gateway::{
    AccountStatus, AdminRepository, AuthorizationServer, MailSlot, OutgoingMail,
    PasswordResetService, DIRECTORY_USER_ROLE,
};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use domain::{
    AdminId, AuditEventType, AuditRepository, Email, NewActionAudit, NewViewAudit, Role, ViewShown,
};
use platform::{PlatformRepository, PrincipalKind};
use serde::Deserialize;
use serde_json::json;

use crate::platform_v1::{require_module_client, ModuleCaller};
use crate::updater_v1::refusal;

/// What the routes use.
#[derive(Clone)]
pub struct ModuleServices {
    pub provider: Option<AuthorizationServer>,
    pub updates: UpdatesService,
    pub admins: Arc<dyn AdminRepository>,
    pub platform: Arc<dyn PlatformRepository>,
    pub resets: PasswordResetService,
    pub audit: Arc<dyn AuditRepository>,
    /// Who may do an action on which resources (decision 0089, step 5).
    pub grantees: Arc<dyn contracts::Grantees>,
    /// The installation's public address, the activation links' base.
    pub link_base: String,
}

impl std::fmt::Debug for ModuleServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleServices").finish_non_exhaustive()
    }
}

/// Mount the routes; without a provider every call is a 503.
pub fn routes(services: ModuleServices) -> Router {
    let provider = services.provider.clone();
    Router::new()
        .route("/v1/platform", get(platform_settings))
        .route("/v1/accounts", get(accounts))
        .route("/v1/accounts/invitations", post(invite))
        .route("/v1/accounts/{id}/activation", post(activation))
        .route("/v1/mail", get(mail_state).post(send_mail))
        .route("/v1/audit", post(audit))
        .route("/v1/audit/silver-reads", post(silver_read))
        .route("/v1/iam/grantees", post(grantees))
        .route("/v1/labels", put(labels))
        .with_state(services)
        .layer(axum::middleware::from_fn_with_state(
            provider,
            require_module_client,
        ))
}

fn unavailable(what: &str, e: impl std::fmt::Display) -> Response {
    tracing::error!("v1 {what}: {e}");
    crate::updater_v1::unavailable()
}

fn bad(why: &str) -> Response {
    refusal(StatusCode::UNPROCESSABLE_ENTITY, why.to_string())
}

/// The module the calling client was registered by.
async fn module_of(s: &ModuleServices, caller: &ModuleCaller) -> Result<String, Box<Response>> {
    let provider = s
        .provider
        .as_ref()
        .ok_or_else(|| Box::new(crate::updater_v1::unavailable()))?;
    provider.client_module(&caller.client).await.ok_or_else(|| {
        Box::new(refusal(
            StatusCode::FORBIDDEN,
            texts::tr!("api.platform.notAModule"),
        ))
    })
}

async fn platform_settings(State(s): State<ModuleServices>) -> Response {
    match s.updates.platform_timezone().await {
        Ok(timezone) => Json(json!({ "timezone": timezone })).into_response(),
        Err(e) => unavailable("platform", e),
    }
}

async fn accounts(State(s): State<ModuleServices>) -> Response {
    match s.admins.list_accounts().await {
        Ok(all) => {
            let accounts: Vec<_> = all
                .iter()
                .map(|a| {
                    json!({ "id": a.id.as_str(), "email": a.email.as_str(),
                            "pending": a.status == AccountStatus::Pending })
                })
                .collect();
            Json(json!({ "accounts": accounts })).into_response()
        }
        Err(e) => unavailable("accounts", format!("{e:?}")),
    }
}

#[derive(Deserialize)]
struct Invitation {
    email: String,
    /// One of the calling module's managed policies.
    policy: String,
}

/// An invited account (the `user` role, no password) with the module's
/// managed policy `policy`; an account that has the e-mail already: `409`.
async fn invite(
    State(s): State<ModuleServices>,
    Extension(caller): Extension<ModuleCaller>,
    Json(body): Json<Invitation>,
) -> Response {
    let module = match module_of(&s, &caller).await {
        Ok(m) => m,
        Err(r) => return *r,
    };
    let declared = match s.updates.declared_modules().await {
        Ok(d) => d,
        Err(e) => return unavailable("accounts/invitations", e),
    };
    let own = declared.iter().any(|d| {
        d.name == module
            && d.installed
            && d.permissions.policies.iter().any(|p| p.name == body.policy)
    });
    if !own {
        return bad("the policy is not one of the module's own");
    }
    let Ok(email) = Email::parse(&body.email) else {
        return bad("not an e-mail address");
    };
    let Ok(role) = Role::parse(DIRECTORY_USER_ROLE) else {
        return unavailable("accounts/invitations", "the role");
    };
    let id = match s.admins.create_invited(&email, None, &role).await {
        Ok(id) => id,
        Err(domain::RepositoryError::EmailTaken) => {
            return refusal(StatusCode::CONFLICT, "an account has that e-mail")
        }
        Err(e) => return unavailable("accounts/invitations", format!("{e:?}")),
    };
    if let Err(e) = s
        .platform
        .attach(PrincipalKind::User, id.as_str(), &[body.policy])
        .await
    {
        return unavailable("accounts/invitations: the policy", format!("{e:?}"));
    }
    (StatusCode::CREATED, Json(json!({ "id": id.as_str() }))).into_response()
}

#[derive(Deserialize)]
struct Activation {
    /// Where it lands once activated: a path of this site.
    next: String,
}

async fn activation(
    State(s): State<ModuleServices>,
    Path(id): Path<String>,
    Json(body): Json<Activation>,
) -> Response {
    if !body.next.starts_with('/') || body.next.starts_with("//") || body.next.contains('\\') {
        return bad("next is a path of this site");
    }
    let id = AdminId::new(id);
    let found = match s.admins.find_by_id(&id).await {
        Ok(found) => found,
        Err(e) => return unavailable("accounts/activation", format!("{e:?}")),
    };
    let Some(account) = found else {
        return refusal(
            StatusCode::NOT_FOUND,
            texts::tr!("api.platform.noSuchSubject"),
        );
    };
    if !account.password_hash.is_pending_activation() {
        return Json(json!({ "url": null })).into_response();
    }
    match s
        .resets
        .activation_link(&id, &s.link_base, Some(&body.next))
        .await
    {
        Ok(url) => Json(json!({ "url": url })).into_response(),
        Err(e) => unavailable("accounts/activation", e),
    }
}

async fn mail_state(State(s): State<ModuleServices>) -> Response {
    Json(json!({ "configured": s.resets.mail_configured() })).into_response()
}

#[derive(Deserialize)]
struct Mail {
    to: Vec<String>,
    subject: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    html: Option<String>,
    /// A notice the core draws with its own look (both parts from the same
    /// blocks), instead of `text` and `html`.
    #[serde(default)]
    notice: Option<Notice>,
}

/// A notice as [`auth_gateway::MailNotice`] draws it.
#[derive(Deserialize)]
struct Notice {
    title: String,
    #[serde(default)]
    badge: Option<String>,
    #[serde(default)]
    paragraphs: Vec<String>,
    #[serde(default)]
    facts: Vec<(String, String)>,
    /// `[label, url]`.
    #[serde(default)]
    action: Option<(String, String)>,
    #[serde(default)]
    footer: Option<String>,
}

impl Notice {
    fn mail(self, to: Vec<String>, subject: String) -> OutgoingMail {
        let mut n = auth_gateway::MailNotice::new(auth_gateway::MailTone::Info, self.title);
        if let Some(badge) = self.badge {
            n = n.badge(badge);
        }
        n = n.prose(self.paragraphs.join("\n\n")).facts(self.facts);
        if let Some((label, url)) = self.action {
            n = n.action(label, url);
        }
        if let Some(footer) = self.footer {
            n = n.footer(footer);
        }
        n.mail(to, subject)
    }
}

/// The installation's mail, to the addresses of its accounts only: the
/// core relays nothing to anyone else. Not configured: `409`.
async fn send_mail(State(s): State<ModuleServices>, Json(body): Json<Mail>) -> Response {
    let has_body = body.notice.is_some() || !body.text.trim().is_empty();
    if body.to.is_empty() || body.subject.trim().is_empty() || !has_body {
        return bad("a mail needs its recipients, a subject and a text or a notice");
    }
    let known = match s.admins.list_accounts().await {
        Ok(all) => all,
        Err(e) => return unavailable("mail", format!("{e:?}")),
    };
    let ours = |to: &str| {
        known
            .iter()
            .any(|a| a.email.as_str().eq_ignore_ascii_case(to))
    };
    if !body.to.iter().all(|to| ours(to)) {
        return bad("a recipient is not an account of this installation");
    }
    let slot: MailSlot = s.resets.mail_slot();
    if !slot.configured() {
        return refusal(StatusCode::CONFLICT, "outgoing mail is not configured");
    }
    let mail = match body.notice {
        Some(notice) => notice.mail(body.to, body.subject),
        None => OutgoingMail {
            to: body.to,
            subject: body.subject,
            text: body.text,
            html: body.html,
        },
    };
    match slot.send(&mail).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) if e.starts_with(auth_gateway::REJECTED) => {
            // Why, as a fixed reason: the server's own text may name the
            // address (sdk decision 0027, point 4).
            let reason = if e.contains("SMTPUTF8") {
                "address_not_ascii"
            } else {
                "rejected"
            };
            tracing::warn!(reason, "v1 mail: not sent, for good");
            refusal(StatusCode::UNPROCESSABLE_ENTITY, reason)
        }
        Err(e) => unavailable("mail", e),
    }
}

#[derive(Deserialize)]
struct Entry {
    /// What happened: `created`, `changed`, `secrets_changed`, `deleted`,
    /// `ran`, `approved`, `viewed` or `credentials_issued`.
    event: String,
    /// The person's account, or none for a machine's.
    #[serde(default)]
    subject: Option<String>,
    /// A service account, or the machine a job's credentials went to.
    #[serde(default)]
    service_account: Option<String>,
    #[serde(default)]
    job: Option<String>,
    /// `<module>:<what>`, the calling module's own prefix.
    action: String,
    resource: String,
    ip: String,
    #[serde(default)]
    user_agent: Option<String>,
    /// A view of values (decision 0069): only with `viewed`.
    #[serde(default)]
    view: Option<View>,
}

#[derive(Deserialize)]
struct View {
    purpose: String,
    #[serde(default)]
    reference: Option<String>,
    rows_shown: u32,
    fields_shown: Vec<String>,
}

fn event_type(event: &str) -> Option<AuditEventType> {
    Some(match event {
        "created" => AuditEventType::ResourceCreated,
        "changed" => AuditEventType::ResourceChanged,
        "secrets_changed" => AuditEventType::SecretsChanged,
        "deleted" => AuditEventType::ResourceDeleted,
        "ran" => AuditEventType::RunStarted,
        "approved" => AuditEventType::DraftApproved,
        "viewed" => AuditEventType::RecordsViewed,
        "credentials_issued" => AuditEventType::CredentialsIssued,
        _ => return None,
    })
}

/// One entry in the installation's audit chain, as the module's own
/// (its prefix on the action); a view's detail only with `viewed`.
async fn audit(
    State(s): State<ModuleServices>,
    Extension(caller): Extension<ModuleCaller>,
    Json(e): Json<Entry>,
) -> Response {
    let module = match module_of(&s, &caller).await {
        Ok(m) => m,
        Err(r) => return *r,
    };
    if !e.action.starts_with(&format!("{module}:")) {
        return bad("the action is not the module's own");
    }
    let Some(event_type) = event_type(&e.event) else {
        return bad("an unknown event");
    };
    let action = NewActionAudit {
        event_type,
        admin_id: e.subject.map(AdminId::new),
        service_account: e.service_account,
        job_id: e.job,
        action: e.action,
        resource: e.resource,
        ip: e.ip,
        user_agent: e.user_agent,
        occurred_at: SystemTime::now(),
    };
    let recorded = match (e.view, event_type) {
        (Some(v), AuditEventType::RecordsViewed) => {
            let shown = ViewShown {
                purpose: v.purpose,
                reference: v.reference,
                rows_shown: v.rows_shown,
                fields_shown: v.fields_shown,
            };
            s.audit.record_view(&NewViewAudit { action, shown }).await
        }
        (Some(_), _) => return bad("a view's detail goes with `viewed` only"),
        (None, _) => s.audit.record_action(&action).await,
    };
    match recorded {
        Ok(_) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => unavailable("audit", err),
    }
}

#[derive(Deserialize)]
struct SilverReadIn {
    account: String,
    reporter: String,
    dataset: String,
    query_id: String,
    statement_digest: String,
    rows_shown: u32,
    fields_shown: Vec<String>,
    #[serde(default)]
    ip: String,
    #[serde(default)]
    user_agent: Option<String>,
    occurred_at: chrono::DateTime<chrono::Utc>,
}

/// A person's read of silver as an engine reported it (decision 0089's
/// amendment): `{recorded}`, `false` when that query's read of that
/// dataset was recorded before.
async fn silver_read(State(s): State<ModuleServices>, Json(r): Json<SilverReadIn>) -> Response {
    let read = domain::NewSilverRead {
        admin_id: AdminId::new(r.account),
        reporter: r.reporter,
        dataset: r.dataset,
        query_id: r.query_id,
        statement_digest: r.statement_digest,
        rows_shown: r.rows_shown,
        fields_shown: r.fields_shown,
        ip: r.ip,
        user_agent: r.user_agent,
        occurred_at: r.occurred_at.into(),
    };
    match s.audit.record_silver_read(&read).await {
        Ok(id) => Json(json!({ "recorded": id.is_some() })).into_response(),
        Err(e) => unavailable("audit/silver-reads", e),
    }
}

#[derive(Deserialize)]
struct GranteesIn {
    action: String,
    resources: Vec<String>,
}

/// Who may do one of the calling module's actions, on which of
/// `resources`: deny unless allowed, an explicit deny wins.
async fn grantees(
    State(s): State<ModuleServices>,
    Extension(caller): Extension<ModuleCaller>,
    Json(q): Json<GranteesIn>,
) -> Response {
    let module = match module_of(&s, &caller).await {
        Ok(m) => m,
        Err(r) => return *r,
    };
    if !q.action.starts_with(&format!("{module}:")) {
        return bad("the action is not the module's own");
    }
    match s.grantees.allowed(&q.action, &q.resources).await {
        Ok(found) => {
            let grantees: Vec<_> = found
                .into_iter()
                .map(|g| json!({ "account": g.account, "resources": g.resources }))
                .collect();
            Json(json!({ "grantees": grantees })).into_response()
        }
        Err(e) => unavailable("iam/grantees", e),
    }
}

/// `PUT /v1/labels`: the installation's words for the calling module's
/// permissions' texts (quality decision 0112, ruling 7).
async fn labels(
    State(s): State<ModuleServices>,
    Extension(caller): Extension<ModuleCaller>,
    Json(body): Json<application::ModuleLabels>,
) -> Response {
    let module = match module_of(&s, &caller).await {
        Ok(m) => m,
        Err(r) => return *r,
    };
    match s.updates.set_module_labels(&module, body).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(application::LabelsRefusal::NoWords) => bad("no_labels"),
        Err(application::LabelsRefusal::Invalid) => bad("labels"),
        Err(application::LabelsRefusal::Unavailable(e)) => unavailable("labels", e),
    }
}
