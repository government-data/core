//! A generic, config-driven OIDC provider adapter implementing the
//! [`OAuthProvider`] port.
//!
//! One adapter serves any standard OIDC provider (Google, an in-house
//! Keycloak, ...): pointing it at a new provider is *configuration*
//! ([`OidcConfig`] — endpoints, client id/secret, scopes), never new code,
//! which is exactly the "add a provider = config, without touching the core"
//! acceptance criterion. A provider that is not OIDC (GitHub, say) is a new
//! `impl OAuthProvider` next to this one — the trait, not this struct, is the
//! extension point.
//!
//! The token/userinfo HTTP calls go through the [`HttpClient`] seam, so this
//! adapter's request-building and response-parsing are unit-tested against a
//! fake transport (no network); production injects [`ReqwestHttpClient`].

use std::sync::Arc;

use async_trait::async_trait;
use auth_gateway::{
    AuthorizeParams, ExchangeRequest, OAuthError, OAuthIdentity, OAuthProvider, ProfilePicture,
    ProviderId,
};
use serde::Deserialize;

use crate::oauth_http::HttpClient;

mod id_token;

/// Configuration for one OIDC provider. Everything here is per-provider and
/// comes from the environment — swapping providers never recompiles.
#[derive(Debug, Clone)]
pub struct OidcConfig {
    /// The provider id (`"google"`), matching the callback path segment.
    pub provider_id: ProviderId,
    /// The OAuth client id.
    pub client_id: String,
    /// The OAuth client secret.
    pub client_secret: String,
    /// The authorization endpoint (where the browser is sent).
    pub auth_endpoint: String,
    /// The token endpoint (server-to-server code exchange).
    pub token_endpoint: String,
    /// The userinfo endpoint (server-to-server, bearer access token).
    pub userinfo_endpoint: String,
    /// The `iss` the id_token must carry (issuer validation).
    pub issuer: String,
    /// Where the provider publishes the keys its id_tokens are signed with.
    /// `None`: read from the issuer's discovery document (`jwks_uri`).
    pub jwks_uri: Option<String>,
    /// The scopes to request (`openid`, `email`, ...).
    pub scopes: Vec<String>,
    /// Treat the reported email as verified even without an
    /// `email_verified: true` claim. For providers that never send the claim
    /// but only hand out addresses they own (a single-tenant Entra ID, say);
    /// left off, such an identity can sign in only once linked by hand.
    pub trust_email: bool,
}

/// A generic OIDC [`OAuthProvider`].
pub struct OidcProvider {
    config: OidcConfig,
    http: Arc<dyn HttpClient>,
    /// The provider's signing keys, as last fetched.
    jwks: id_token::JwksCache,
}

impl std::fmt::Debug for OidcProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OidcProvider")
            .field("provider_id", &self.config.provider_id)
            .field("issuer", &self.config.issuer)
            .finish_non_exhaustive()
    }
}

impl OidcProvider {
    /// Build the provider from its config and an HTTP transport.
    pub fn new(config: OidcConfig, http: Arc<dyn HttpClient>) -> Self {
        Self {
            config,
            http,
            jwks: id_token::JwksCache::default(),
        }
    }
}

/// The subset of the token response we consume.
#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    id_token: String,
}

/// The subset of the userinfo response we consume.
#[derive(Debug, Deserialize)]
struct UserInfo {
    sub: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_verified: Option<Verified>,
    /// The profile picture's URL (OIDC `picture`).
    #[serde(default)]
    picture: Option<String>,
}

/// `email_verified` is a boolean in the spec, but some providers (AWS
/// Cognito, older Keycloak mappers) send the string `"true"`.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Verified {
    Bool(bool),
    Text(String),
}

impl Verified {
    fn is_true(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Text(s) => s.eq_ignore_ascii_case("true"),
        }
    }
}

#[async_trait]
impl OAuthProvider for OidcProvider {
    fn id(&self) -> ProviderId {
        self.config.provider_id.clone()
    }

    fn authorize_url(&self, params: &AuthorizeParams) -> String {
        // Build with `reqwest::Url` so every value is correctly percent-encoded.
        let scope = self.config.scopes.join(" ");
        let query = [
            ("response_type", "code"),
            ("client_id", self.config.client_id.as_str()),
            ("redirect_uri", params.redirect_uri.as_str()),
            ("scope", scope.as_str()),
            ("state", params.state.as_str()),
            ("nonce", params.nonce.as_str()),
            ("code_challenge", params.code_challenge.as_str()),
            ("code_challenge_method", "S256"),
        ];
        match reqwest::Url::parse_with_params(&self.config.auth_endpoint, query) {
            Ok(url) => url.to_string(),
            // A malformed configured endpoint is a config error; surfacing it
            // as an obviously-broken URL is fine here since `begin` validated
            // the provider exists, and the browser redirect will simply fail
            // loudly rather than silently.
            Err(_) => self.config.auth_endpoint.clone(),
        }
    }

    async fn exchange_code(&self, request: &ExchangeRequest) -> Result<OAuthIdentity, OAuthError> {
        // 1. Redeem the code (with the PKCE verifier) at the token endpoint.
        let form = vec![
            ("grant_type".to_string(), "authorization_code".to_string()),
            ("code".to_string(), request.code.clone()),
            ("redirect_uri".to_string(), request.redirect_uri.clone()),
            ("client_id".to_string(), self.config.client_id.clone()),
            (
                "client_secret".to_string(),
                self.config.client_secret.clone(),
            ),
            ("code_verifier".to_string(), request.code_verifier.clone()),
        ];
        let response = self
            .http
            .post_form(&self.config.token_endpoint, &form, None)
            .await
            .map_err(|e| OAuthError::Provider(e.to_string()))?;
        if !response.is_success() {
            return Err(OAuthError::ExchangeRejected(format!(
                "token endpoint returned {}",
                response.status
            )));
        }
        let token: TokenResponse = serde_json::from_str(&response.body)
            .map_err(|e| OAuthError::Provider(format!("token response: {e}")))?;

        // 2. Check the id_token: its signature against the provider's keys
        //    (JWKS), then nonce, issuer, audience, expiry and issue time.
        self.verify_id_token(&token.id_token, &request.expected_nonce)
            .await?;

        // 3. The identity of record comes from userinfo (subject + email).
        let userinfo = self
            .http
            .get_bearer(&self.config.userinfo_endpoint, &token.access_token)
            .await
            .map_err(|e| OAuthError::Provider(e.to_string()))?;
        if !userinfo.is_success() {
            return Err(OAuthError::Provider(format!(
                "userinfo endpoint returned {}",
                userinfo.status
            )));
        }
        let info: UserInfo = serde_json::from_str(&userinfo.body)
            .map_err(|e| OAuthError::Provider(format!("userinfo response: {e}")))?;

        let email = info
            .email
            .map(|e| e.trim().to_string())
            .filter(|e| !e.is_empty());
        let email_verified = email.is_some()
            && match info.email_verified {
                Some(v) => v.is_true(),
                None => self.config.trust_email,
            };
        let picture = match info.picture.as_deref() {
            Some(url) => self.fetch_picture(url, &token.access_token).await,
            None => None,
        };
        Ok(OAuthIdentity {
            provider: self.config.provider_id.clone(),
            subject: info.sub,
            email,
            email_verified,
            picture,
        })
    }
}

impl OidcProvider {
    /// Fetch the profile picture, best effort: a picture that cannot be had
    /// (not https, not an accepted image, too big, unreachable) is skipped,
    /// never a reason to refuse the sign-in. The access token goes along only
    /// to the userinfo host (Entra ID serves the photo from Graph); a picture
    /// on another host (Google's CDN) is fetched without it.
    async fn fetch_picture(&self, url: &str, access_token: &str) -> Option<ProfilePicture> {
        let parsed = reqwest::Url::parse(url)
            .ok()
            .filter(|u| u.scheme() == "https")?;
        let same_host = reqwest::Url::parse(&self.config.userinfo_endpoint)
            .ok()
            .is_some_and(|u| u.host_str() == parsed.host_str());
        let bearer = same_host.then_some(access_token);
        match self
            .http
            .get_bytes(parsed.as_str(), bearer, ProfilePicture::MAX_BYTES)
            .await
        {
            Ok((content_type, bytes))
                if ProfilePicture::accepts(&content_type) && !bytes.is_empty() =>
            {
                Some(ProfilePicture {
                    content_type,
                    bytes,
                })
            }
            Ok((content_type, _)) => {
                tracing::debug!(%content_type, "profile picture skipped: not an accepted image");
                None
            }
            Err(e) => {
                tracing::debug!("profile picture skipped: {e}");
                None
            }
        }
    }
}

/// The endpoints an OIDC issuer publishes in its discovery document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OidcEndpoints {
    pub issuer: String,
    pub auth_endpoint: String,
    pub token_endpoint: String,
    pub userinfo_endpoint: String,
}

#[derive(Debug, Deserialize)]
struct DiscoveryDocument {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    userinfo_endpoint: Option<String>,
}

/// Why an issuer's discovery document could not be read: a kind the
/// settings page says in the person's language, and the detail (the URL,
/// the status, the parser's words) that goes with it untranslated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveryError {
    /// The issuer did not answer (DNS, TLS, connection, time-out).
    Unreachable(String),
    /// It answered with a status other than 2xx (`url`, `status`).
    Status { url: String, status: String },
    /// Its answer is not an OIDC discovery document.
    NotOidc(String),
    /// The document publishes no `userinfo_endpoint`.
    NoUserinfo,
}

impl std::fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(e) => write!(f, "the issuer did not answer: {e}"),
            Self::Status { url, status } => write!(f, "{url} answered {status}"),
            Self::NotOidc(e) => write!(f, "not an OIDC discovery document: {e}"),
            Self::NoUserinfo => f.write_str("the issuer publishes no userinfo_endpoint"),
        }
    }
}

impl std::error::Error for DiscoveryError {}

/// Read `{issuer}/.well-known/openid-configuration`, so an admin types only
/// the issuer (for Entra ID, `https://login.microsoftonline.com/{tenant}/v2.0`).
pub async fn discover_oidc(issuer: &str) -> Result<OidcEndpoints, DiscoveryError> {
    let url = format!(
        "{}/.well-known/openid-configuration",
        issuer.trim().trim_end_matches('/')
    );
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(|e| DiscoveryError::Unreachable(e.to_string()))?;
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| DiscoveryError::Unreachable(format!("{url}: {e}")))?;
    let status = response.status();
    if !status.is_success() {
        return Err(DiscoveryError::Status {
            url,
            status: status.to_string(),
        });
    }
    let body = response
        .text()
        .await
        .map_err(|e| DiscoveryError::Unreachable(format!("{url}: {e}")))?;
    parse_discovery(&body)
}

fn parse_discovery(body: &str) -> Result<OidcEndpoints, DiscoveryError> {
    let doc: DiscoveryDocument =
        serde_json::from_str(body).map_err(|e| DiscoveryError::NotOidc(e.to_string()))?;
    Ok(OidcEndpoints {
        issuer: doc.issuer,
        auth_endpoint: doc.authorization_endpoint,
        token_endpoint: doc.token_endpoint,
        userinfo_endpoint: doc.userinfo_endpoint.ok_or(DiscoveryError::NoUserinfo)?,
    })
}

#[cfg(test)]
mod tests;
