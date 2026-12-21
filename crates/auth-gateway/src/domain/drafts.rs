//! Form drafts: what a person was typing in a form and had not saved yet,
//! kept by the server so it survives the session's end (the shell sends the
//! page to sign in and every in-memory value is gone). One draft per person
//! and form key, kept [`DRAFT_TTL`] after its last save; the person's own
//! only, removed at an explicit sign-out and with the account.

use std::time::{Duration, SystemTime};

use async_trait::async_trait;

use super::{AdminId, RepositoryError};

/// How long a draft is kept after its last save.
pub const DRAFT_TTL: Duration = Duration::from_secs(24 * 3600);

/// The largest draft body kept (its JSON, in bytes).
pub const DRAFT_MAX_BYTES: usize = 256 * 1024;

/// The longest form key.
pub const DRAFT_KEY_MAX: usize = 200;

/// A form's key: the route, the form's id and, when the form edits one, the
/// entity's id (`quality.datasets:map:asesores`). Letters, digits and
/// `. _ - : ~`, 1 to [`DRAFT_KEY_MAX`] characters; the client encodes any
/// other character of an entity id as `~XX`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftKey(String);

/// Why a key was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftKeyError {
    /// Empty or longer than [`DRAFT_KEY_MAX`].
    Length,
    /// A character outside the key's set.
    Character,
}

impl DraftKey {
    /// Check `raw` as a form key.
    pub fn parse(raw: &str) -> Result<Self, DraftKeyError> {
        if raw.is_empty() || raw.len() > DRAFT_KEY_MAX {
            return Err(DraftKeyError::Length);
        }
        if !raw.bytes().all(allowed) {
            return Err(DraftKeyError::Character);
        }
        Ok(Self(raw.to_string()))
    }

    /// The key as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn allowed(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':' | b'~')
}

/// A kept draft: the form's values (a JSON object, as the client sent it).
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub body: serde_json::Value,
    pub updated_at: SystemTime,
    pub expires_at: SystemTime,
}

/// Where drafts are kept (the core's PostgreSQL). Every call leaves out, and
/// removes, drafts past their expiry.
#[async_trait]
pub trait DraftStore: Send + Sync {
    /// Keep `body` as `account`'s draft of `key` until `now + ttl`.
    async fn put(
        &self,
        account: &AdminId,
        key: &DraftKey,
        body: &serde_json::Value,
        ttl: Duration,
    ) -> Result<(), RepositoryError>;

    /// `account`'s live draft of `key`, if any.
    async fn get(
        &self,
        account: &AdminId,
        key: &DraftKey,
    ) -> Result<Option<Draft>, RepositoryError>;

    /// Forget `account`'s draft of `key` (nothing when there is none).
    async fn delete(&self, account: &AdminId, key: &DraftKey) -> Result<(), RepositoryError>;

    /// Forget every draft of `account` (an explicit sign-out); how many.
    async fn delete_all(&self, account: &AdminId) -> Result<u64, RepositoryError>;

    /// Remove every expired draft; how many.
    async fn purge_expired(&self) -> Result<u64, RepositoryError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_route_form_and_entity_key_is_taken() {
        let key = DraftKey::parse("quality.datasets:map:asesores").unwrap();
        assert_eq!(key.as_str(), "quality.datasets:map:asesores");
        assert!(DraftKey::parse("settings.mail:mail").is_ok());
        assert!(DraftKey::parse("quality:map:DMBd~2EAsesores_1-x").is_ok());
    }

    #[test]
    fn empty_or_long_keys_are_refused() {
        assert_eq!(DraftKey::parse(""), Err(DraftKeyError::Length));
        let long = "a".repeat(DRAFT_KEY_MAX + 1);
        assert_eq!(DraftKey::parse(&long), Err(DraftKeyError::Length));
        assert!(DraftKey::parse(&"a".repeat(DRAFT_KEY_MAX)).is_ok());
    }

    #[test]
    fn characters_outside_the_set_are_refused() {
        for bad in ["a/b", "a b", "a%2Fb", "a?b", "ñ", "a\nb", "../x", "a#b"] {
            assert_eq!(DraftKey::parse(bad), Err(DraftKeyError::Character), "{bad}");
        }
    }
}
