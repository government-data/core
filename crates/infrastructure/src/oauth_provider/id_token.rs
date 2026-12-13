//! Checking an id_token as OIDC Core (3.1.3.7) asks: its signature against
//! the provider's published keys (the JWKS at discovery's `jwks_uri`), then
//! `iss`, `aud` (and `azp`), `exp`, `iat`, `nbf` and the flow's `nonce`.
//!
//! The keys are cached per provider for an hour and fetched again at once
//! when a token names a `kid` the cache does not have (a key rotation), at
//! most every [`REFETCH_FLOOR`] so a burst of such tokens cannot hammer the
//! provider. Only asymmetric algorithms are accepted (RSA PKCS#1 and PSS,
//! ECDSA P-256/P-384, Ed25519): `none` and the HMAC family never verify.

use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use auth_gateway::OAuthError;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ring::signature::{self, UnparsedPublicKey};
use serde::Deserialize;

use super::OidcProvider;

/// Clock skew tolerated on `exp`, `iat` and `nbf`, in seconds.
pub(super) const SKEW_SECS: i64 = 60;
/// How long fetched keys are used before asking again.
const JWKS_TTL: Duration = Duration::from_secs(3600);
/// The shortest time between two fetches forced by an unknown `kid`.
const REFETCH_FLOOR: Duration = Duration::from_secs(30);

/// The provider's keys, as last fetched.
#[derive(Debug, Default)]
pub(super) struct JwksCache {
    inner: Mutex<Option<Cached>>,
}

#[derive(Debug, Clone)]
struct Cached {
    keys: Vec<Jwk>,
    fetched: Instant,
}

/// One public key of a JWKS (the members we read).
#[derive(Debug, Clone, Deserialize)]
pub(super) struct Jwk {
    kty: String,
    #[serde(default)]
    kid: Option<String>,
    #[serde(default, rename = "use")]
    key_use: Option<String>,
    #[serde(default)]
    alg: Option<String>,
    #[serde(default)]
    crv: Option<String>,
    #[serde(default)]
    n: Option<String>,
    #[serde(default)]
    e: Option<String>,
    #[serde(default)]
    x: Option<String>,
    #[serde(default)]
    y: Option<String>,
}

#[derive(Debug, Deserialize)]
struct JwkSet {
    keys: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct Header {
    alg: String,
    #[serde(default)]
    kid: Option<String>,
    #[serde(default)]
    crit: Option<serde_json::Value>,
}

/// The id_token claims we validate.
#[derive(Debug, Deserialize)]
struct Claims {
    iss: String,
    #[serde(default)]
    aud: Audience,
    #[serde(default)]
    azp: Option<String>,
    #[serde(default)]
    nonce: Option<String>,
    #[serde(default)]
    exp: Option<f64>,
    #[serde(default)]
    iat: Option<f64>,
    #[serde(default)]
    nbf: Option<f64>,
}

/// `aud` may be a single string or an array of strings.
#[derive(Debug, Default, Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
    #[default]
    None,
}

impl Audience {
    fn contains(&self, value: &str) -> bool {
        match self {
            Self::One(s) => s == value,
            Self::Many(v) => v.iter().any(|s| s == value),
            Self::None => false,
        }
    }

    fn several(&self) -> bool {
        matches!(self, Self::Many(v) if v.len() > 1)
    }
}

#[derive(Debug, Deserialize)]
struct Discovery {
    issuer: String,
    jwks_uri: Option<String>,
}

fn rejected(message: impl Into<String>) -> OAuthError {
    OAuthError::ExchangeRejected(message.into())
}

fn b64(part: &str, what: &str) -> Result<Vec<u8>, OAuthError> {
    URL_SAFE_NO_PAD
        .decode(part.trim_end_matches('='))
        .map_err(|e| rejected(format!("id_token {what}: {e}")))
}

impl JwksCache {
    fn get(&self) -> Option<Cached> {
        self.inner.lock().ok().and_then(|c| c.clone())
    }

    fn put(&self, keys: Vec<Jwk>) {
        if let Ok(mut c) = self.inner.lock() {
            *c = Some(Cached {
                keys,
                fetched: Instant::now(),
            });
        }
    }
}

#[cfg(test)]
impl JwksCache {
    /// Make the cached keys look `by` older.
    pub(super) fn age_for_test(&self, by: Duration) {
        if let Ok(mut c) = self.inner.lock() {
            if let Some(c) = c.as_mut() {
                c.fetched -= by;
            }
        }
    }
}

#[cfg(test)]
impl OidcProvider {
    /// Fetch (and cache) the keys now.
    pub(super) async fn keys_for_test(&self) {
        self.keys(false).await.unwrap();
    }
}

impl OidcProvider {
    /// Check `id_token` (signature and claims) against this provider.
    pub(super) async fn verify_id_token(
        &self,
        id_token: &str,
        expected_nonce: &str,
    ) -> Result<(), OAuthError> {
        let mut parts = id_token.split('.');
        let (Some(header), Some(payload), Some(sig), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(rejected("id_token is not a signed JWT"));
        };
        let head: Header = serde_json::from_slice(&b64(header, "header")?)
            .map_err(|e| rejected(format!("id_token header: {e}")))?;
        if head.crit.is_some() {
            return Err(rejected("id_token header has critical extensions"));
        }
        let algorithm = Algorithm::of(&head.alg)
            .ok_or_else(|| rejected(format!("id_token algorithm {} is not accepted", head.alg)))?;
        let signature = b64(sig, "signature")?;
        let message = &id_token[..header.len() + 1 + payload.len()];

        let mut keys = self.keys(false).await?;
        let named = |keys: &[Jwk]| match &head.kid {
            Some(kid) => keys.iter().any(|k| k.kid.as_deref() == Some(kid)),
            None => true,
        };
        if !named(&keys) {
            // A key the cache does not have: the provider may have rotated.
            keys = self.keys(true).await?;
        }
        let verified = keys
            .iter()
            .filter(|k| head.kid.is_none() || k.kid == head.kid)
            .filter(|k| algorithm.fits(k))
            .any(|k| algorithm.verify(k, message.as_bytes(), &signature));
        if !verified {
            return Err(rejected(format!(
                "id_token signature does not verify with the provider's keys (alg {}, kid {})",
                head.alg,
                head.kid.as_deref().unwrap_or("none")
            )));
        }
        let claims: Claims = serde_json::from_slice(&b64(payload, "payload")?)
            .map_err(|e| rejected(format!("id_token claims: {e}")))?;
        self.check_claims(&claims, expected_nonce)
    }

    fn check_claims(&self, claims: &Claims, expected_nonce: &str) -> Result<(), OAuthError> {
        if claims.nonce.as_deref() != Some(expected_nonce) {
            return Err(rejected("id_token nonce mismatch"));
        }
        if claims.iss != self.config.issuer {
            return Err(rejected(format!(
                "id_token issuer {} is not {}",
                claims.iss, self.config.issuer
            )));
        }
        if !claims.aud.contains(&self.config.client_id) {
            return Err(rejected("id_token audience does not name this client"));
        }
        if (claims.aud.several() || claims.azp.is_some())
            && claims.azp.as_deref() != Some(self.config.client_id.as_str())
        {
            return Err(rejected(
                "id_token authorized party (azp) is not this client",
            ));
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let exp = claims
            .exp
            .ok_or_else(|| rejected("id_token has no expiry (exp)"))?;
        if (exp as i64) + SKEW_SECS <= now {
            return Err(rejected("id_token has expired"));
        }
        let iat = claims
            .iat
            .ok_or_else(|| rejected("id_token has no issue time (iat)"))?;
        if (iat as i64) - SKEW_SECS > now {
            return Err(rejected("id_token was issued in the future (iat)"));
        }
        if claims.nbf.is_some_and(|nbf| (nbf as i64) - SKEW_SECS > now) {
            return Err(rejected("id_token is not valid yet (nbf)"));
        }
        Ok(())
    }

    /// The provider's keys: cached, or fetched when stale (or, with `force`,
    /// when the cache is older than [`REFETCH_FLOOR`]). A failed fetch falls
    /// back on keys already had.
    async fn keys(&self, force: bool) -> Result<Vec<Jwk>, OAuthError> {
        let cached = self.jwks.get();
        if let Some(c) = &cached {
            let age = c.fetched.elapsed();
            if (!force && age < JWKS_TTL) || (force && age < REFETCH_FLOOR) {
                return Ok(c.keys.clone());
            }
        }
        match self.fetch_keys().await {
            Ok(keys) => {
                self.jwks.put(keys.clone());
                Ok(keys)
            }
            Err(e) => match cached {
                Some(c) => {
                    tracing::warn!(provider = %self.config.provider_id, "{e}; using the keys fetched before");
                    Ok(c.keys)
                }
                None => Err(OAuthError::Provider(e)),
            },
        }
    }

    async fn fetch_keys(&self) -> Result<Vec<Jwk>, String> {
        let uri = match &self.config.jwks_uri {
            Some(uri) => uri.clone(),
            None => self.discover_jwks_uri().await?,
        };
        let response = self
            .http
            .get(&uri)
            .await
            .map_err(|e| format!("jwks {uri}: {e}"))?;
        if !response.is_success() {
            return Err(format!("jwks {uri} answered {}", response.status));
        }
        let set: JwkSet =
            serde_json::from_str(&response.body).map_err(|e| format!("jwks {uri}: {e}"))?;
        // A key we cannot read (another kty, a private member) is skipped.
        let keys: Vec<Jwk> = set
            .keys
            .into_iter()
            .filter_map(|k| serde_json::from_value(k).ok())
            .collect();
        if keys.is_empty() {
            return Err(format!("jwks {uri} has no usable key"));
        }
        Ok(keys)
    }

    async fn discover_jwks_uri(&self) -> Result<String, String> {
        let url = format!(
            "{}/.well-known/openid-configuration",
            self.config.issuer.trim_end_matches('/')
        );
        let response = self
            .http
            .get(&url)
            .await
            .map_err(|e| format!("discovery {url}: {e}"))?;
        if !response.is_success() {
            return Err(format!("discovery {url} answered {}", response.status));
        }
        let doc: Discovery =
            serde_json::from_str(&response.body).map_err(|e| format!("discovery {url}: {e}"))?;
        if doc.issuer != self.config.issuer {
            return Err(format!(
                "discovery {url} names issuer {}, not {}",
                doc.issuer, self.config.issuer
            ));
        }
        doc.jwks_uri
            .ok_or_else(|| format!("discovery {url} publishes no jwks_uri"))
    }
}

/// The signature algorithms accepted.
#[derive(Debug, Clone, Copy)]
enum Algorithm {
    Rsa(&'static signature::RsaParameters),
    Ec(&'static str, &'static signature::EcdsaVerificationAlgorithm),
    Ed25519,
}

impl Algorithm {
    fn of(alg: &str) -> Option<Self> {
        Some(match alg {
            "RS256" => Self::Rsa(&signature::RSA_PKCS1_2048_8192_SHA256),
            "RS384" => Self::Rsa(&signature::RSA_PKCS1_2048_8192_SHA384),
            "RS512" => Self::Rsa(&signature::RSA_PKCS1_2048_8192_SHA512),
            "PS256" => Self::Rsa(&signature::RSA_PSS_2048_8192_SHA256),
            "PS384" => Self::Rsa(&signature::RSA_PSS_2048_8192_SHA384),
            "PS512" => Self::Rsa(&signature::RSA_PSS_2048_8192_SHA512),
            "ES256" => Self::Ec("P-256", &signature::ECDSA_P256_SHA256_FIXED),
            "ES384" => Self::Ec("P-384", &signature::ECDSA_P384_SHA384_FIXED),
            "EdDSA" => Self::Ed25519,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Rsa(_) => "RSA",
            Self::Ec(..) => "EC",
            Self::Ed25519 => "OKP",
        }
    }

    /// Whether `key` may verify this algorithm: its type and curve, and, when
    /// it says so, its `alg` and `use`.
    fn fits(self, key: &Jwk) -> bool {
        let curve = match self {
            Self::Ec(crv, _) => Some(crv),
            Self::Ed25519 => Some("Ed25519"),
            Self::Rsa(_) => None,
        };
        key.kty == self.name()
            && curve.is_none_or(|c| key.crv.as_deref() == Some(c))
            && key.key_use.as_deref().is_none_or(|u| u == "sig")
            && key
                .alg
                .as_deref()
                .is_none_or(|a| Self::of(a).is_some_and(|o| o.same(self)))
    }

    fn same(self, other: Self) -> bool {
        match (self, other) {
            (Self::Rsa(a), Self::Rsa(b)) => std::ptr::eq(a, b),
            (Self::Ec(a, _), Self::Ec(b, _)) => a == b,
            (Self::Ed25519, Self::Ed25519) => true,
            _ => false,
        }
    }

    fn verify(self, key: &Jwk, message: &[u8], sig: &[u8]) -> bool {
        let part = |v: &Option<String>| {
            v.as_deref()
                .and_then(|s| URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).ok())
        };
        match self {
            Self::Rsa(params) => {
                let (Some(n), Some(e)) = (part(&key.n), part(&key.e)) else {
                    return false;
                };
                signature::RsaPublicKeyComponents { n, e }
                    .verify(params, message, sig)
                    .is_ok()
            }
            Self::Ec(_, alg) => {
                let (Some(x), Some(y)) = (part(&key.x), part(&key.y)) else {
                    return false;
                };
                let mut point = Vec::with_capacity(1 + x.len() + y.len());
                point.push(4);
                point.extend_from_slice(&x);
                point.extend_from_slice(&y);
                UnparsedPublicKey::new(alg, point)
                    .verify(message, sig)
                    .is_ok()
            }
            Self::Ed25519 => part(&key.x).is_some_and(|x| {
                UnparsedPublicKey::new(&signature::ED25519, x)
                    .verify(message, sig)
                    .is_ok()
            }),
        }
    }
}
