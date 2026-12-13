use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use std::sync::Mutex;

use crate::oauth_http::{HttpError, HttpResponse};

fn config() -> OidcConfig {
    OidcConfig {
        provider_id: ProviderId::parse("google").unwrap(),
        client_id: "client-123".to_string(),
        client_secret: "secret-xyz".to_string(),
        auth_endpoint: "https://accounts.example.com/authorize".to_string(),
        token_endpoint: "https://accounts.example.com/token".to_string(),
        userinfo_endpoint: "https://accounts.example.com/userinfo".to_string(),
        issuer: "https://accounts.example.com".to_string(),
        jwks_uri: None,
        scopes: vec!["openid".to_string(), "email".to_string()],
        trust_email: false,
    }
}

/// Build an id_token signed with the provider's test key (ES256).
fn fake_id_token(nonce: &str, iss: &str, aud: &str, exp: i64) -> String {
    keys::es256().sign(&serde_json::json!({
        "nonce": nonce, "iss": iss, "aud": aud, "exp": exp, "iat": keys::now()
    }))
}

/// A scripted HTTP client: returns the queued token response for the POST
/// and the queued userinfo response for the GET.
struct ScriptedHttp {
    token: HttpResponse,
    userinfo: HttpResponse,
    posted_form: Mutex<Option<Vec<(String, String)>>>,
    /// What a picture GET answers, and the (url, bearer) it was asked with.
    picture: Mutex<Option<(String, Vec<u8>)>>,
    picture_asked: Mutex<Vec<(String, Option<String>)>>,
    /// The JWKS the provider publishes, and the URLs fetched without
    /// credentials (discovery, JWKS).
    jwks: Mutex<serde_json::Value>,
    fetched: Mutex<Vec<String>>,
}

#[async_trait]
impl HttpClient for ScriptedHttp {
    async fn post_form(
        &self,
        _url: &str,
        form: &[(String, String)],
        _bearer: Option<&str>,
    ) -> Result<HttpResponse, HttpError> {
        *self.posted_form.lock().unwrap() = Some(form.to_vec());
        Ok(self.token.clone())
    }
    async fn get_bearer(&self, _url: &str, _bearer: &str) -> Result<HttpResponse, HttpError> {
        Ok(self.userinfo.clone())
    }
    async fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
        self.fetched.lock().unwrap().push(url.to_string());
        let body = match url {
            "https://accounts.example.com/.well-known/openid-configuration" => {
                serde_json::json!({
                    "issuer": "https://accounts.example.com",
                    "jwks_uri": "https://accounts.example.com/keys",
                })
            }
            "https://accounts.example.com/keys" => self.jwks.lock().unwrap().clone(),
            _ => {
                return Ok(HttpResponse {
                    status: 404,
                    body: String::new(),
                })
            }
        };
        Ok(HttpResponse {
            status: 200,
            body: body.to_string(),
        })
    }
    async fn get_bytes(
        &self,
        url: &str,
        bearer: Option<&str>,
        _max: usize,
    ) -> Result<(String, Vec<u8>), HttpError> {
        self.picture_asked
            .lock()
            .unwrap()
            .push((url.to_string(), bearer.map(str::to_string)));
        self.picture
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| HttpError("no picture".into()))
    }
}

fn provider(token_body: String, userinfo_body: String) -> (OidcProvider, Arc<ScriptedHttp>) {
    provider_with(config(), token_body, userinfo_body)
}

fn provider_with(
    config: OidcConfig,
    token_body: String,
    userinfo_body: String,
) -> (OidcProvider, Arc<ScriptedHttp>) {
    let http = Arc::new(ScriptedHttp {
        token: HttpResponse {
            status: 200,
            body: token_body,
        },
        userinfo: HttpResponse {
            status: 200,
            body: userinfo_body,
        },
        posted_form: Mutex::new(None),
        picture: Mutex::new(None),
        picture_asked: Mutex::new(Vec::new()),
        jwks: Mutex::new(serde_json::json!({"keys": [keys::es256().jwk()]})),
        fetched: Mutex::new(Vec::new()),
    });
    (OidcProvider::new(config, http.clone()), http)
}

#[test]
fn authorize_url_carries_every_pkce_and_oidc_param() {
    let (provider, _) = provider(String::new(), String::new());
    let url = provider.authorize_url(&AuthorizeParams {
        state: "st".to_string(),
        nonce: "no".to_string(),
        code_challenge: "ch".to_string(),
        redirect_uri: "https://app.example.com/cb".to_string(),
    });
    assert!(url.starts_with("https://accounts.example.com/authorize?"));
    assert!(url.contains("response_type=code"));
    assert!(url.contains("client_id=client-123"));
    assert!(url.contains("code_challenge=ch"));
    assert!(url.contains("code_challenge_method=S256"));
    assert!(url.contains("state=st"));
    assert!(url.contains("nonce=no"));
    // The redirect URI is percent-encoded.
    assert!(url.contains("redirect_uri=https%3A%2F%2Fapp.example.com%2Fcb"));
}

fn exchange_request(nonce: &str) -> ExchangeRequest {
    ExchangeRequest {
        code: "the-code".to_string(),
        code_verifier: "the-verifier".to_string(),
        redirect_uri: "https://app.example.com/cb".to_string(),
        expected_nonce: nonce.to_string(),
    }
}

#[tokio::test]
async fn exchange_returns_the_userinfo_identity_and_sends_pkce_verifier() {
    let id_token = fake_id_token(
        "expected-nonce",
        "https://accounts.example.com",
        "client-123",
        9_999_999_999,
    );
    let token_body = serde_json::json!({"access_token": "at", "id_token": id_token}).to_string();
    let userinfo_body =
        serde_json::json!({"sub": "google-sub-1", "email": "admin@example.com"}).to_string();
    let (provider, http) = provider(token_body, userinfo_body);

    let identity = provider
        .exchange_code(&exchange_request("expected-nonce"))
        .await
        .unwrap();
    assert_eq!(identity.subject, "google-sub-1");
    assert_eq!(identity.email.as_deref(), Some("admin@example.com"));
    // No `email_verified` claim, and the provider is not trusted.
    assert!(!identity.email_verified);
    assert_eq!(identity.provider, ProviderId::parse("google").unwrap());

    // The token POST carried the PKCE verifier (the whole point of PKCE).
    let form = http.posted_form.lock().unwrap().clone().unwrap();
    assert!(form
        .iter()
        .any(|(k, v)| k == "code_verifier" && v == "the-verifier"));
    assert!(form
        .iter()
        .any(|(k, v)| k == "grant_type" && v == "authorization_code"));
}

/// The identity for a userinfo body, with or without `trust_email`.
async fn identity_for(userinfo: serde_json::Value, trust_email: bool) -> OAuthIdentity {
    let id_token = fake_id_token(
        "expected-nonce",
        "https://accounts.example.com",
        "client-123",
        9_999_999_999,
    );
    let token_body = serde_json::json!({"access_token": "at", "id_token": id_token}).to_string();
    let (provider, _) = provider_with(
        OidcConfig {
            trust_email,
            ..config()
        },
        token_body,
        userinfo.to_string(),
    );
    provider
        .exchange_code(&exchange_request("expected-nonce"))
        .await
        .unwrap()
}

#[tokio::test]
async fn the_email_is_verified_only_when_the_provider_says_so_or_is_trusted() {
    let verified = |v: serde_json::Value| serde_json::json!({"sub": "s", "email": "a@example.com", "email_verified": v});
    assert!(
        identity_for(verified(true.into()), false)
            .await
            .email_verified
    );
    assert!(
        identity_for(verified("true".into()), false)
            .await
            .email_verified
    );
    assert!(
        !identity_for(verified(false.into()), false)
            .await
            .email_verified
    );
    // Trusting the provider does not override an explicit `false`.
    assert!(
        !identity_for(verified(false.into()), true)
            .await
            .email_verified
    );

    let unclaimed = serde_json::json!({"sub": "s", "email": "a@example.com"});
    assert!(!identity_for(unclaimed.clone(), false).await.email_verified);
    assert!(identity_for(unclaimed, true).await.email_verified);
}

#[tokio::test]
async fn a_provider_without_email_still_yields_an_identity() {
    let identity = identity_for(serde_json::json!({"sub": "s"}), true).await;
    assert_eq!(identity.subject, "s");
    assert_eq!(identity.email, None);
    assert!(!identity.email_verified);
}

#[tokio::test]
async fn exchange_rejects_a_nonce_mismatch() {
    let id_token = fake_id_token(
        "a-different-nonce",
        "https://accounts.example.com",
        "client-123",
        9_999_999_999,
    );
    let token_body = serde_json::json!({"access_token": "at", "id_token": id_token}).to_string();
    let (provider, _) = provider(token_body, String::new());

    assert!(matches!(
        provider
            .exchange_code(&exchange_request("expected-nonce"))
            .await,
        Err(OAuthError::ExchangeRejected(_))
    ));
}

#[tokio::test]
async fn exchange_rejects_a_wrong_audience() {
    let id_token = fake_id_token(
        "expected-nonce",
        "https://accounts.example.com",
        "some-other-client",
        9_999_999_999,
    );
    let token_body = serde_json::json!({"access_token": "at", "id_token": id_token}).to_string();
    let (provider, _) = provider(token_body, String::new());

    assert!(matches!(
        provider
            .exchange_code(&exchange_request("expected-nonce"))
            .await,
        Err(OAuthError::ExchangeRejected(_))
    ));
}

#[tokio::test]
async fn exchange_rejects_an_expired_id_token() {
    let id_token = fake_id_token(
        "expected-nonce",
        "https://accounts.example.com",
        "client-123",
        1, // 1970 — long expired
    );
    let token_body = serde_json::json!({"access_token": "at", "id_token": id_token}).to_string();
    let (provider, _) = provider(token_body, String::new());

    assert!(matches!(
        provider
            .exchange_code(&exchange_request("expected-nonce"))
            .await,
        Err(OAuthError::ExchangeRejected(_))
    ));
}

#[test]
fn a_discovery_document_yields_the_endpoints() {
    let doc = r#"{"issuer":"https://login.microsoftonline.com/t/v2.0",
            "authorization_endpoint":"https://login.microsoftonline.com/t/oauth2/v2.0/authorize",
            "token_endpoint":"https://login.microsoftonline.com/t/oauth2/v2.0/token",
            "userinfo_endpoint":"https://graph.microsoft.com/oidc/userinfo"}"#;
    let e = parse_discovery(doc).unwrap();
    assert_eq!(e.issuer, "https://login.microsoftonline.com/t/v2.0");
    assert!(e.token_endpoint.ends_with("/token"));
    assert_eq!(
        parse_discovery(r#"{"issuer":"x","authorization_endpoint":"a","token_endpoint":"t"}"#),
        Err(super::DiscoveryError::NoUserinfo)
    );
    assert!(matches!(
        parse_discovery("<html>"),
        Err(super::DiscoveryError::NotOidc(_))
    ));
}

#[tokio::test]
async fn the_picture_is_kept_without_leaking_the_token_and_only_if_it_is_an_image() {
    let id_token = fake_id_token(
        "n",
        "https://accounts.example.com",
        "client-123",
        9_999_999_999,
    );
    let token_body = serde_json::json!({"access_token": "at", "id_token": id_token}).to_string();
    let on_cdn = serde_json::json!({
        "sub": "s", "picture": "https://lh3.cdn.example.com/a/foto=s96-c"
    })
    .to_string();

    // Google: on its CDN, fetched without the access token.
    let (oidc, http) = provider(token_body.clone(), on_cdn.clone());
    *http.picture.lock().unwrap() = Some(("image/jpeg".into(), vec![0xff, 0xd8, 0xff]));
    let identity = oidc.exchange_code(&exchange_request("n")).await.unwrap();
    let picture = identity.picture.unwrap();
    assert_eq!(picture.content_type, "image/jpeg");
    assert_eq!(picture.bytes, vec![0xff, 0xd8, 0xff]);
    assert_eq!(
        http.picture_asked.lock().unwrap().as_slice(),
        [("https://lh3.cdn.example.com/a/foto=s96-c".to_string(), None)]
    );

    // Entra ID style: on the userinfo host, with the token.
    let same_host = serde_json::json!({
        "sub": "s", "picture": "https://accounts.example.com/me/photo"
    })
    .to_string();
    let (oidc, http) = provider(token_body.clone(), same_host);
    *http.picture.lock().unwrap() = Some(("image/png".into(), vec![1]));
    let identity = oidc.exchange_code(&exchange_request("n")).await.unwrap();
    assert!(identity.picture.is_some());
    assert_eq!(
        http.picture_asked.lock().unwrap()[0].1.as_deref(),
        Some("at")
    );

    // An SVG, a failed fetch or a plain-http URL: no picture, still signed in.
    let (oidc, http) = provider(token_body.clone(), on_cdn);
    *http.picture.lock().unwrap() = Some(("image/svg+xml".into(), b"<svg/>".to_vec()));
    assert!(oidc
        .exchange_code(&exchange_request("n"))
        .await
        .unwrap()
        .picture
        .is_none());
    let plain = serde_json::json!({"sub": "s", "picture": "http://x.example.com/p"}).to_string();
    let (oidc, http) = provider(token_body, plain);
    assert!(oidc
        .exchange_code(&exchange_request("n"))
        .await
        .unwrap()
        .picture
        .is_none());
    assert!(http.picture_asked.lock().unwrap().is_empty());
}

/// Test signing keys: one ES256 (ring) and one RS256 (rsa) of the provider,
/// and an ES256 key of nobody (a forger's).
mod keys {
    use std::sync::OnceLock;

    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;
    use ring::rand::SystemRandom;
    use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
    use rsa::traits::PublicKeyParts;

    pub(super) fn now() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    }

    pub(super) enum TestKey {
        Es256(EcdsaKeyPair, &'static str),
        Rs256(rsa::RsaPrivateKey, &'static str),
    }

    impl TestKey {
        fn es(kid: &'static str) -> Self {
            let rng = SystemRandom::new();
            let pkcs8 =
                EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
            Self::Es256(
                EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
                    .unwrap(),
                kid,
            )
        }

        pub(super) fn kid(&self) -> &'static str {
            match self {
                Self::Es256(_, kid) | Self::Rs256(_, kid) => kid,
            }
        }

        /// The public key as a JWK.
        pub(super) fn jwk(&self) -> serde_json::Value {
            let b = |v: &[u8]| URL_SAFE_NO_PAD.encode(v);
            match self {
                Self::Es256(k, kid) => {
                    let point = k.public_key().as_ref();
                    serde_json::json!({"kty": "EC", "crv": "P-256", "kid": kid, "use": "sig",
                        "alg": "ES256", "x": b(&point[1..33]), "y": b(&point[33..65])})
                }
                Self::Rs256(k, kid) => serde_json::json!({"kty": "RSA", "kid": kid,
                    "alg": "RS256", "n": b(&k.n().to_bytes_be()), "e": b(&k.e().to_bytes_be())}),
            }
        }

        /// A compact JWS of `claims`, its header naming this key.
        pub(super) fn sign(&self, claims: &serde_json::Value) -> String {
            let alg = match self {
                Self::Es256(..) => "ES256",
                Self::Rs256(..) => "RS256",
            };
            self.sign_with(&serde_json::json!({"alg": alg, "kid": self.kid()}), claims)
        }

        pub(super) fn sign_with(
            &self,
            header: &serde_json::Value,
            claims: &serde_json::Value,
        ) -> String {
            let input = format!(
                "{}.{}",
                URL_SAFE_NO_PAD.encode(header.to_string()),
                URL_SAFE_NO_PAD.encode(claims.to_string())
            );
            let sig = match self {
                Self::Es256(k, _) => k
                    .sign(&SystemRandom::new(), input.as_bytes())
                    .unwrap()
                    .as_ref()
                    .to_vec(),
                Self::Rs256(k, _) => {
                    // DigestInfo for SHA-256, then the hash (PKCS#1 v1.5).
                    let mut info = vec![
                        0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03,
                        0x04, 0x02, 0x01, 0x05, 0x00, 0x04, 0x20,
                    ];
                    info.extend_from_slice(
                        ring::digest::digest(&ring::digest::SHA256, input.as_bytes()).as_ref(),
                    );
                    k.sign(rsa::Pkcs1v15Sign::new_unprefixed(), &info).unwrap()
                }
            };
            format!("{input}.{}", URL_SAFE_NO_PAD.encode(sig))
        }
    }

    /// The provider's ES256 key.
    pub(super) fn es256() -> &'static TestKey {
        static KEY: OnceLock<TestKey> = OnceLock::new();
        KEY.get_or_init(|| TestKey::es("es-1"))
    }

    /// A second ES256 key of the provider (after a rotation).
    pub(super) fn es256_rotated() -> &'static TestKey {
        static KEY: OnceLock<TestKey> = OnceLock::new();
        KEY.get_or_init(|| TestKey::es("es-2"))
    }

    /// A key the provider never published, claiming the provider's kid.
    pub(super) fn forger() -> &'static TestKey {
        static KEY: OnceLock<TestKey> = OnceLock::new();
        KEY.get_or_init(|| TestKey::es("es-1"))
    }

    /// The provider's RS256 key.
    pub(super) fn rs256() -> &'static TestKey {
        static KEY: OnceLock<TestKey> = OnceLock::new();
        KEY.get_or_init(|| {
            TestKey::Rs256(
                rsa::RsaPrivateKey::new(&mut rand::rngs::OsRng, 2048).unwrap(),
                "rs-1",
            )
        })
    }
}

/// A change to an id_token's claims.
type Edit = Box<dyn FnOnce(&mut serde_json::Map<String, serde_json::Value>)>;

/// The id_token's claims, valid by default; `edit` changes them.
fn claims(edit: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>)) -> serde_json::Value {
    let mut c = serde_json::json!({
        "iss": "https://accounts.example.com", "aud": "client-123", "nonce": "n",
        "exp": keys::now() + 300, "iat": keys::now(), "sub": "s"
    });
    edit(c.as_object_mut().unwrap());
    c
}

/// Exchange a code whose token response carries `id_token`, against a
/// provider publishing `jwks`.
async fn exchange_with(
    id_token: String,
    jwks: serde_json::Value,
) -> (Result<OAuthIdentity, OAuthError>, Arc<ScriptedHttp>) {
    let token_body = serde_json::json!({"access_token": "at", "id_token": id_token}).to_string();
    let (oidc, http) = provider(token_body, serde_json::json!({"sub": "s"}).to_string());
    *http.jwks.lock().unwrap() = jwks;
    let result = oidc.exchange_code(&exchange_request("n")).await;
    (result, http)
}

fn rejected_with(result: Result<OAuthIdentity, OAuthError>, words: &str) {
    match result {
        Err(OAuthError::ExchangeRejected(m)) => {
            assert!(m.contains(words), "{m:?} does not say {words:?}")
        }
        other => panic!("expected a rejection saying {words:?}, got {other:?}"),
    }
}

#[tokio::test]
async fn a_token_signed_with_the_published_keys_passes_es256_and_rs256() {
    let jwks = serde_json::json!({"keys": [keys::es256().jwk(), keys::rs256().jwk()]});
    for key in [keys::es256(), keys::rs256()] {
        let (result, http) = exchange_with(key.sign(&claims(|_| {})), jwks.clone()).await;
        assert_eq!(result.unwrap().subject, "s");
        // The keys' address came from the issuer's discovery document.
        assert_eq!(
            http.fetched.lock().unwrap().as_slice(),
            [
                "https://accounts.example.com/.well-known/openid-configuration".to_string(),
                "https://accounts.example.com/keys".to_string()
            ]
        );
    }
}

#[tokio::test]
async fn a_forged_tampered_or_unsigned_token_is_refused() {
    let jwks = serde_json::json!({"keys": [keys::es256().jwk()]});
    // Signed by a key the provider never published (same kid).
    let forged = keys::forger().sign(&claims(|_| {}));
    rejected_with(exchange_with(forged, jwks.clone()).await.0, "signature");

    // A claim changed after signing.
    let good = keys::es256().sign(&claims(|_| {}));
    let mut parts: Vec<&str> = good.split('.').collect();
    let changed = URL_SAFE_NO_PAD.encode(
        claims(|c| {
            c.insert("sub".into(), "someone-else".into());
        })
        .to_string(),
    );
    parts[1] = &changed;
    rejected_with(
        exchange_with(parts.join("."), jwks.clone()).await.0,
        "signature",
    );

    // alg none, and HS256 "signed" with the public key's bytes.
    for alg in ["none", "HS256"] {
        let token = keys::es256().sign_with(
            &serde_json::json!({"alg": alg, "kid": "es-1"}),
            &claims(|_| {}),
        );
        rejected_with(exchange_with(token, jwks.clone()).await.0, "not accepted");
    }
    // Not a JWS at all.
    rejected_with(
        exchange_with("a.b".into(), jwks.clone()).await.0,
        "not a signed JWT",
    );
    // An RS256 header pointing at the EC key: the key does not fit.
    let token = keys::es256().sign_with(
        &serde_json::json!({"alg": "RS256", "kid": "es-1"}),
        &claims(|_| {}),
    );
    rejected_with(exchange_with(token, jwks).await.0, "signature");
}

#[tokio::test]
async fn the_claims_are_checked_after_the_signature() {
    let jwks = serde_json::json!({"keys": [keys::es256().jwk()]});
    let cases: Vec<(&str, Edit)> = vec![
        (
            "issuer",
            Box::new(|c| {
                c.insert("iss".into(), "https://evil.example.com".into());
            }),
        ),
        (
            "audience",
            Box::new(|c| {
                c.insert("aud".into(), "another-client".into());
            }),
        ),
        (
            "azp",
            Box::new(|c| {
                c.insert("aud".into(), serde_json::json!(["client-123", "x"]));
            }),
        ),
        (
            "nonce",
            Box::new(|c| {
                c.insert("nonce".into(), "other".into());
            }),
        ),
        (
            "expired",
            Box::new(|c| {
                c.insert("exp".into(), (keys::now() - 120).into());
            }),
        ),
        (
            "no expiry",
            Box::new(|c| {
                c.remove("exp");
            }),
        ),
        (
            "future",
            Box::new(|c| {
                c.insert("iat".into(), (keys::now() + 600).into());
            }),
        ),
        (
            "no issue time",
            Box::new(|c| {
                c.remove("iat");
            }),
        ),
        (
            "not valid yet",
            Box::new(|c| {
                c.insert("nbf".into(), (keys::now() + 600).into());
            }),
        ),
    ];
    for (words, edit) in cases {
        let token = keys::es256().sign(&claims(edit));
        rejected_with(exchange_with(token, jwks.clone()).await.0, words);
    }
    // Within the skew: expired 30 s ago, issued 30 s ahead.
    let token = keys::es256().sign(&claims(|c| {
        c.insert("exp".into(), (keys::now() - 30).into());
        c.insert("iat".into(), (keys::now() + 30).into());
    }));
    assert!(exchange_with(token, jwks.clone()).await.0.is_ok());
    // Several audiences with this client as the authorized party.
    let token = keys::es256().sign(&claims(|c| {
        c.insert("aud".into(), serde_json::json!(["client-123", "x"]));
        c.insert("azp".into(), "client-123".into());
    }));
    assert!(exchange_with(token, jwks).await.0.is_ok());
}

#[tokio::test]
async fn keys_are_cached_and_fetched_again_for_an_unknown_kid() {
    let token_body =
        |t: String| serde_json::json!({"access_token": "at", "id_token": t}).to_string();
    let (oidc, http) = provider(
        token_body(keys::es256().sign(&claims(|_| {}))),
        serde_json::json!({"sub": "s"}).to_string(),
    );
    oidc.exchange_code(&exchange_request("n")).await.unwrap();
    oidc.exchange_code(&exchange_request("n")).await.unwrap();
    let jwks_fetches = |http: &ScriptedHttp| {
        http.fetched
            .lock()
            .unwrap()
            .iter()
            .filter(|u| u.ends_with("/keys"))
            .count()
    };
    assert_eq!(jwks_fetches(&http), 1, "the second sign-in uses the cache");

    // The provider rotates to es-2: a token naming it makes us fetch again
    // once the cache is older than the floor between forced fetches (30 s;
    // the cache's age is set back for the test).
    let (oidc2, http2) = provider(
        token_body(keys::es256_rotated().sign(&claims(|_| {}))),
        serde_json::json!({"sub": "s"}).to_string(),
    );
    // Prime oidc2's cache with the old key, then rotate.
    *http2.jwks.lock().unwrap() = serde_json::json!({"keys": [keys::es256().jwk()]});
    oidc2.keys_for_test().await;
    *http2.jwks.lock().unwrap() = serde_json::json!({"keys": [keys::es256_rotated().jwk()]});
    oidc2.jwks.age_for_test(std::time::Duration::from_secs(31));
    assert_eq!(
        oidc2
            .exchange_code(&exchange_request("n"))
            .await
            .unwrap()
            .subject,
        "s"
    );
    assert_eq!(jwks_fetches(&http2), 2);

    // Within the floor, an unknown kid does not fetch again: refused.
    let (oidc3, http3) = provider(
        token_body(keys::es256_rotated().sign(&claims(|_| {}))),
        serde_json::json!({"sub": "s"}).to_string(),
    );
    oidc3.keys_for_test().await;
    *http3.jwks.lock().unwrap() = serde_json::json!({"keys": [keys::es256_rotated().jwk()]});
    rejected_with(
        oidc3.exchange_code(&exchange_request("n")).await,
        "signature",
    );
    assert_eq!(jwks_fetches(&http3), 1);
}
