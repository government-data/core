//! Service accounts' tokens (ADR 0016): integrations and scripts call the API
//! with `Authorization: Bearer <access key>.<secret>` instead of a session
//! cookie. Quality decision 0114, point 4: a module's gate
//! (`/auth/verify`) takes them too, so an entity's ETL lands files.

use crate::domain::{AdminId, RepositoryError, Role};

/// What every access key starts with, so a leaked token is recognisable.
pub const ACCESS_KEY_PREFIX: &str = "CAL";
/// The characters after the prefix (no `0`, `1`, `I`, `O`).
pub const ACCESS_KEY_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
/// How many characters follow the prefix.
pub const ACCESS_KEY_TAIL: usize = 16;
/// The secret: 32 random bytes as lowercase hex.
pub const SECRET_HEX_LEN: usize = 64;

/// A token split into its parts; only built by [`parse_token`], so its
/// shape is checked. Never printed: `Debug` names the access key only.
#[derive(Clone, PartialEq, Eq)]
pub struct ParsedToken<'a> {
    /// The public part: finds the account.
    pub access_key: &'a str,
    /// The secret part: only its SHA-256 is stored.
    pub secret: &'a str,
}

impl std::fmt::Debug for ParsedToken<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParsedToken")
            .field("access_key", &self.access_key)
            .finish_non_exhaustive()
    }
}

/// Whether `key` is an access key: the prefix, then exactly
/// [`ACCESS_KEY_TAIL`] characters of [`ACCESS_KEY_ALPHABET`].
pub fn is_access_key(key: &str) -> bool {
    key.strip_prefix(ACCESS_KEY_PREFIX).is_some_and(|tail| {
        tail.len() == ACCESS_KEY_TAIL && tail.bytes().all(|b| ACCESS_KEY_ALPHABET.contains(&b))
    })
}

/// A service account's token, `<access key>.<secret>`, split; `None` for
/// anything else (a session token, a JWT, a typo), so the caller can tell a
/// token of ours from another kind of bearer without asking the database.
pub fn parse_token(token: &str) -> Option<ParsedToken<'_>> {
    let (access_key, secret) = token.split_once('.')?;
    let secret_ok = secret.len() == SECRET_HEX_LEN
        && secret
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    (is_access_key(access_key) && secret_ok).then_some(ParsedToken { access_key, secret })
}

/// Who a valid token speaks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServicePrincipal {
    pub service_account_id: String,
    /// Its owner: the token can do at most what the owner can.
    pub owner_id: AdminId,
    pub owner_role: Role,
}

/// Port: check a service account's token.
#[async_trait::async_trait]
pub trait ServiceTokens: Send + Sync {
    /// `Ok(None)` if it is not a token of a live service account (unknown,
    /// wrong secret, expired, disabled, or its owner is gone, locked or not
    /// activated).
    async fn verify(&self, token: &str) -> Result<Option<ServicePrincipal>, RepositoryError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn key_tail() -> impl Strategy<Value = String> {
        proptest::collection::vec(
            proptest::sample::select(ACCESS_KEY_ALPHABET.to_vec()),
            ACCESS_KEY_TAIL,
        )
        .prop_map(|b| String::from_utf8(b).unwrap())
    }

    fn secret() -> impl Strategy<Value = String> {
        proptest::collection::vec(any::<u8>(), 32)
            .prop_map(|b| b.iter().map(|x| format!("{x:02x}")).collect())
    }

    fn token() -> impl Strategy<Value = (String, String)> {
        (key_tail(), secret()).prop_map(|(t, s)| (format!("{ACCESS_KEY_PREFIX}{t}"), s))
    }

    #[test]
    fn a_minted_shape_parses_into_its_parts() {
        let key = format!("{ACCESS_KEY_PREFIX}{}", "A".repeat(ACCESS_KEY_TAIL));
        let secret = "0".repeat(SECRET_HEX_LEN);
        let t = format!("{key}.{secret}");
        let p = parse_token(&t).unwrap();
        assert_eq!((p.access_key, p.secret), (key.as_str(), secret.as_str()));
        assert!(!format!("{p:?}").contains(&secret));
    }

    #[test]
    fn other_bearers_are_not_ours() {
        for t in [
            "",
            ".",
            "CAL",
            "eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiJ4In0.c2ln",
            "s3ss10n-t0ken",
            &format!("cal{}.{}", "A".repeat(16), "0".repeat(64)),
            &format!(
                "CAL{}.{}",
                "A".repeat(16),
                "0".repeat(64).to_uppercase() + "A"
            ),
            &format!("CAL{}.{}.x", "A".repeat(16), "0".repeat(64)),
            &format!("CAL{}.{}", "O".repeat(16), "0".repeat(64)),
            &format!(" CAL{}.{}", "A".repeat(16), "0".repeat(64)),
        ] {
            assert!(parse_token(t).is_none(), "{t:?}");
        }
    }

    proptest! {
        #[test]
        fn every_well_formed_token_round_trips((key, secret) in token()) {
            let t = format!("{key}.{secret}");
            let p = parse_token(&t).expect("parses");
            prop_assert_eq!(p.access_key, key.as_str());
            prop_assert_eq!(p.secret, secret.as_str());
        }

        #[test]
        fn changing_one_byte_never_yields_the_same_parts(
            (key, secret) in token(),
            at in 0usize..(3 + ACCESS_KEY_TAIL + 1 + SECRET_HEX_LEN),
            by in 1u8..=255,
        ) {
            let t = format!("{key}.{secret}");
            let mut bytes = t.clone().into_bytes();
            bytes[at] = bytes[at].wrapping_add(by);
            if let Ok(changed) = String::from_utf8(bytes) {
                if let Some(p) = parse_token(&changed) {
                    prop_assert!(p.access_key != key || p.secret != secret);
                }
            }
        }

        #[test]
        fn arbitrary_text_never_panics_and_parses_only_the_shape(s in ".{0,120}") {
            if let Some(p) = parse_token(&s) {
                prop_assert!(is_access_key(p.access_key));
                prop_assert_eq!(p.secret.len(), SECRET_HEX_LEN);
                prop_assert_eq!(s.len(), p.access_key.len() + 1 + SECRET_HEX_LEN);
            }
        }

        #[test]
        fn a_wrong_length_is_refused((key, secret) in token(), cut in 1usize..SECRET_HEX_LEN) {
            let short = format!("{key}.{}", &secret[cut..]);
            prop_assert!(parse_token(&short).is_none());
            let long = format!("{key}.{secret}{}", &secret[..cut]);
            prop_assert!(parse_token(&long).is_none());
        }
    }
}
