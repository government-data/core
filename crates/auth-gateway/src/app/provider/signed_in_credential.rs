//! Credentials a module made from a person's sign-in with this provider,
//! and whether they still stand: the lake console's (RustFS's STS session
//! token after `AssumeRoleWithWebIdentity`) last 12 hours in RustFS, which
//! knows nothing of a policy taken away or an account signed out. The
//! lake's gate asks the core before each request; for such a credential
//! the core answers by the person, now.

use base64::Engine;
use serde_json::Value;

use super::AuthorizationServer;
use crate::domain::{AdminId, ClientId};

/// What a module's session token says of the person it was made for. Read
/// from the token's payload without checking its signature: the module
/// checks that, and this only takes access away, so a forged token gains
/// nothing here it would not be refused by the module.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SignedInCredential {
    /// The person (`sub`), our account id.
    pub person: String,
    /// The values of the module's role claim it carries (RustFS's
    /// `policy`: comma-separated, or a list).
    pub values: Vec<String>,
}

impl SignedInCredential {
    /// The credential in `token`, a JWT whose payload has a `sub` and names
    /// `issuer` (ours) in one of its claims (RustFS:
    /// `x-rustfs-internal-oidc-issuer`); `None` for any other token (a
    /// machine's `AssumeRole`, whose session names no issuer of ours).
    pub fn read(token: &str, issuer: &str) -> Option<Self> {
        let payload = token.split('.').nth(1)?;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload.trim_end_matches('='))
            .ok()?;
        let claims: Value = serde_json::from_slice(&bytes).ok()?;
        let claims = claims.as_object()?;
        let ours = claims
            .iter()
            .any(|(name, v)| name != "iss" && v.as_str() == Some(issuer));
        if !ours {
            return None;
        }
        let person = claims.get("sub")?.as_str()?.to_string();
        let values = match claims.get("policy") {
            Some(Value::String(s)) => s
                .split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(String::from)
                .collect(),
            Some(Value::Array(list)) => list
                .iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect(),
            _ => Vec::new(),
        };
        Some(Self { person, values })
    }
}

impl AuthorizationServer {
    /// Whether `client`'s role claim would still give the person every
    /// value `credential` carries: the client is there and enabled, the
    /// account exists, and it holds now the action of each value (and of
    /// one at least). Anything unreadable is a no.
    pub async fn still_gives(&self, client: &str, credential: &SignedInCredential) -> bool {
        let Ok(id) = ClientId::parse(client) else {
            return false;
        };
        let Ok(Some(client)) = self.clients.find(&id).await else {
            return false;
        };
        if client.disabled() {
            return false;
        }
        let account = AdminId::new(credential.person.as_str());
        let Ok(Some(admin)) = self.admins.find_by_id(&account).await else {
            return false;
        };
        let Some((_, now)) = self.role_claim(&client, &admin).await else {
            return false;
        };
        !now.is_empty() && credential.values.iter().all(|v| now.contains(v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(payload: &str) -> String {
        let b64 = |s: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(s);
        format!("{}.{}.sig", b64(r#"{"alg":"HS512"}"#), b64(payload))
    }

    const ISSUER: &str = "https://qd.test/api";

    #[test]
    fn a_console_session_token_names_the_person_and_their_policies() {
        let t = token(
            r#"{"iss":"rustfs-oidc","sub":"p-1","policy":"consoleAdmin,readonly",
                "x-rustfs-internal-oidc-issuer":"https://qd.test/api"}"#,
        );
        assert_eq!(
            SignedInCredential::read(&t, ISSUER),
            Some(SignedInCredential {
                person: "p-1".into(),
                values: vec!["consoleAdmin".into(), "readonly".into()],
            })
        );
    }

    #[test]
    fn a_token_of_no_sign_in_with_us_is_none() {
        // A machine's AssumeRole: no issuer of ours.
        let machine = token(r#"{"parent":"svc","exp":1,"sub":"svc"}"#);
        assert_eq!(SignedInCredential::read(&machine, ISSUER), None);
        // Another provider's.
        let other = token(r#"{"sub":"p","x-issuer":"https://elsewhere"}"#);
        assert_eq!(SignedInCredential::read(&other, ISSUER), None);
        // Our issuer as `iss` only: not a module's credential.
        let ours = token(r#"{"sub":"p","iss":"https://qd.test/api"}"#);
        assert_eq!(SignedInCredential::read(&ours, ISSUER), None);
        assert_eq!(SignedInCredential::read("not a jwt", ISSUER), None);
    }

    #[test]
    fn without_a_person_it_is_none() {
        let t = token(r#"{"x-rustfs-internal-oidc-issuer":"https://qd.test/api"}"#);
        assert_eq!(SignedInCredential::read(&t, ISSUER), None);
    }
}
