//! The administrator's entry from the server (the installer, or the
//! admin access command): an account and a link to choose its password,
//! with no password anywhere.

use domain::{Email, Role};

use super::{PasswordResetService, ACTIVATION_FORM_PATH, ACTIVATION_TTL, RESET_FORM_PATH};
use crate::app::account_mail::{activation_mail, reset_mail};
use crate::{NewAdmin, PasswordHash};
use domain::AdminId;

/// What [`PasswordResetService::admin_access`] left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminAccess {
    pub admin: AdminId,
    /// There was no account and this one was created, pending.
    pub created: bool,
    /// The link to choose the password; `None` if the account already has one
    /// and `force` was not asked.
    pub link: Option<String>,
    /// The link also went out by email.
    pub emailed: bool,
}

/// Why the administrator's entry was not given.
#[derive(Debug)]
pub enum AccessError {
    InvalidEmail(String),
    /// There are accounts already and none with that email.
    UnknownAccount,
    /// That account's password is in the directory (LDAP / AD).
    DirectoryAccount,
    Internal(String),
}

impl std::fmt::Display for AccessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidEmail(e) => write!(f, "invalid email: {e}"),
            Self::UnknownAccount => f.write_str("there are accounts and none has that email"),
            Self::DirectoryAccount => f.write_str("that account's password lives in the directory"),
            Self::Internal(msg) => write!(f, "internal error: {msg}"),
        }
    }
}

impl std::error::Error for AccessError {}

fn access_internal(e: impl std::fmt::Display) -> AccessError {
    AccessError::Internal(e.to_string())
}

impl PasswordResetService {
    /// The administrator's entry from the server (the installer, or
    /// the admin access command), with no password anywhere: if there is no
    /// account, it creates `email`'s as a pending administrator, and gives a
    /// link to choose the password. For an account that already chose it, only
    /// with `force` (it was lost and there is no outgoing mail). With outgoing
    /// mail, the link also reaches the account.
    pub async fn admin_access(
        &self,
        email: &str,
        link_base: &str,
        force: bool,
    ) -> Result<AdminAccess, AccessError> {
        let email =
            Email::parse(email.trim()).map_err(|e| AccessError::InvalidEmail(e.to_string()))?;
        let mut created = false;
        let account = match self
            .admins
            .find_by_email(&email)
            .await
            .map_err(access_internal)?
        {
            Some(account) => account,
            None if self.admins.count().await.map_err(access_internal)? == 0 => {
                let id = self
                    .admins
                    .insert(&NewAdmin {
                        email,
                        password_hash: PasswordHash::pending_activation(),
                        role: Role::admin(),
                    })
                    .await
                    .map_err(access_internal)?;
                created = true;
                self.admins
                    .find_by_id(&id)
                    .await
                    .map_err(access_internal)?
                    .ok_or_else(|| AccessError::Internal("the new admin vanished".into()))?
            }
            None => return Err(AccessError::UnknownAccount),
        };
        if account.password_hash.is_directory_managed() {
            return Err(AccessError::DirectoryAccount);
        }
        let pending = account.password_hash.is_pending_activation();
        if !pending && !force {
            return Ok(AdminAccess {
                admin: account.id,
                created,
                link: None,
                emailed: false,
            });
        }

        let token = self.tokens.generate();
        self.store
            .issue(
                &account.id,
                &self.tokens.hash(&token),
                self.clock.now() + ACTIVATION_TTL,
            )
            .await
            .map_err(access_internal)?;
        let path = if pending {
            ACTIVATION_FORM_PATH
        } else {
            RESET_FORM_PATH
        };
        let link = format!("{}{path}#{token}", link_base.trim().trim_end_matches('/'));
        let emailed = if self.mail.configured() {
            let mail = texts::within(self.mail.notice_language(), async {
                let name = account.display_name.as_deref();
                if pending {
                    activation_mail(&account.email, name, &link, ACTIVATION_TTL)
                } else {
                    reset_mail(&account.email, name, &link, ACTIVATION_TTL)
                }
            })
            .await;
            match self.mail.send(&mail).await {
                Ok(()) => true,
                Err(e) => {
                    tracing::warn!("admin access: could not send the email: {e}");
                    false
                }
            }
        } else {
            false
        };
        Ok(AdminAccess {
            admin: account.id,
            created,
            link: Some(link),
            emailed,
        })
    }
}
