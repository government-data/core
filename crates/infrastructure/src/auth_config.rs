//! The authentication settings every binary that signs people in reads from
//! the environment (`server`, `cuenta`): password, lockout and session
//! policies, the argon2 cost and the login rate limit.

use std::str::FromStr;
use std::time::Duration;

use auth_gateway::{LockoutPolicy, PasswordPolicy, SessionPolicy};
use http_kit::rate_limit::{RateLimitConfig, SignInLimits};

use crate::Argon2Params;

/// Authentication configuration: the password policy, lockout policy, and argon2
/// cost parameters, all sourced from the environment so an operator tunes them
/// without a rebuild. The secrets themselves (the bootstrap password) are read
/// separately at the point of use, never held here.
#[derive(Debug, Clone)]
pub struct AuthConfig {
    /// Argon2id cost parameters (OWASP defaults).
    pub argon2: Argon2Params,
    /// The password-strength policy enforced at bootstrap.
    pub password_policy: PasswordPolicy,
    /// The progressive lockout policy applied on failed logins, per account.
    pub lockout_policy: LockoutPolicy,
    /// The same, per client IP: its own threshold, since an office behind
    /// one NAT shares an address.
    pub ip_lockout_policy: LockoutPolicy,
    /// The session idle/absolute expiration policy.
    pub session_policy: SessionPolicy,
    /// The app-level rate limit on login attempts per account; joining a
    /// machine (`/install/join`) is limited by it too, per client IP.
    pub login_rate_limit: RateLimitConfig,
    /// The app-level rate limit per client IP of the sign-in, and apart of
    /// the activation and password-reset links: sized for an office.
    pub login_ip_rate_limit: RateLimitConfig,
    /// The activation and password-reset links' limit, per token and per
    /// email a reset is asked for.
    pub link_rate_limit: RateLimitConfig,
    /// How long a password-reset link works.
    pub password_reset_ttl: Duration,
}

impl AuthConfig {
    /// Read the auth configuration from the environment.
    ///
    /// Password policy:
    /// - `ADMIN_PASSWORD_MIN_LENGTH` (default `12`)
    /// - `ADMIN_PASSWORD_REQUIRE_UPPERCASE` / `_LOWERCASE` / `_DIGIT` (default `true`)
    /// - `ADMIN_PASSWORD_REQUIRE_SYMBOL` (default `false`)
    ///
    /// Lockout policy:
    /// - `ADMIN_LOCKOUT_MAX_ATTEMPTS` (default `5`)
    /// - `ADMIN_LOCKOUT_BASE_SECONDS` (default `60`)
    /// - `ADMIN_LOCKOUT_MAX_SECONDS` (default `3600`)
    /// - `ADMIN_LOCKOUT_IP_MAX_ATTEMPTS` (default `50`): failures in a row
    ///   from one client IP, with no sign-in between, before that address is
    ///   locked (same delays)
    ///
    /// Session policy:
    /// - `SESSION_IDLE_TIMEOUT_SECS` (default `28800`, 8 hours)
    /// - `SESSION_ABSOLUTE_TIMEOUT_SECS` (default `43200`, 12 hours)
    ///
    /// Login rate limits (app-level, independent of Traefik's edge limit),
    /// all over the same window:
    /// - `LOGIN_RATE_LIMIT_WINDOW_SECS` (default `60`)
    /// - `LOGIN_RATE_LIMIT_MAX_REQUESTS` (default `10`): sign-in attempts per
    ///   submitted account email (and machine joins per IP)
    /// - `LOGIN_RATE_LIMIT_IP_MAX_REQUESTS` (default `300`): sign-in attempts
    ///   per client IP, sized for an office behind one NAT; the activation and
    ///   password-reset links count apart, with the same number
    /// - `LINK_RATE_LIMIT_MAX_REQUESTS` (default `10`): uses of one
    ///   activation or password-reset link, and reset e-mails asked per
    ///   address
    ///
    /// Password recovery:
    /// - `PASSWORD_RESET_TTL_MINUTES` (default `30`): how long an emailed
    ///   reset link works
    ///
    /// Argon2 parameters follow [`Argon2Params::from_env`] (OWASP defaults). A
    /// present-but-unparseable value is an error, never a silent fallback.
    pub fn from_env() -> Result<Self, AuthConfigError> {
        let recommended = PasswordPolicy::recommended();
        let password_policy = PasswordPolicy {
            min_length: parse_var("ADMIN_PASSWORD_MIN_LENGTH", recommended.min_length)?,
            require_uppercase: parse_bool(
                "ADMIN_PASSWORD_REQUIRE_UPPERCASE",
                recommended.require_uppercase,
            )?,
            require_lowercase: parse_bool(
                "ADMIN_PASSWORD_REQUIRE_LOWERCASE",
                recommended.require_lowercase,
            )?,
            require_digit: parse_bool("ADMIN_PASSWORD_REQUIRE_DIGIT", recommended.require_digit)?,
            require_symbol: parse_bool(
                "ADMIN_PASSWORD_REQUIRE_SYMBOL",
                recommended.require_symbol,
            )?,
        };

        let lockout = LockoutPolicy::recommended();
        let lockout_policy = LockoutPolicy {
            max_attempts: parse_var("ADMIN_LOCKOUT_MAX_ATTEMPTS", lockout.max_attempts)?,
            base_delay: Duration::from_secs(parse_var(
                "ADMIN_LOCKOUT_BASE_SECONDS",
                lockout.base_delay.as_secs(),
            )?),
            max_delay: Duration::from_secs(parse_var(
                "ADMIN_LOCKOUT_MAX_SECONDS",
                lockout.max_delay.as_secs(),
            )?),
        };

        let argon2 = Argon2Params::from_env()
            .map_err(|e| AuthConfigError::InvalidValue("ARGON2_*".to_string(), e.to_string()))?;

        let recommended_session = SessionPolicy::recommended();
        let session_policy = SessionPolicy {
            idle_timeout: Duration::from_secs(parse_var(
                "SESSION_IDLE_TIMEOUT_SECS",
                recommended_session.idle_timeout.as_secs(),
            )?),
            absolute_timeout: Duration::from_secs(parse_var(
                "SESSION_ABSOLUTE_TIMEOUT_SECS",
                recommended_session.absolute_timeout.as_secs(),
            )?),
        };

        let defaults = SignInLimits::recommended();
        let window = Duration::from_secs(parse_var(
            "LOGIN_RATE_LIMIT_WINDOW_SECS",
            defaults.per_ip.window.as_secs(),
        )?);
        let limit = |key: &str, default: u32| -> Result<RateLimitConfig, AuthConfigError> {
            Ok(RateLimitConfig {
                max_requests: parse_var(key, default)?,
                window,
            })
        };
        let login_rate_limit = limit(
            "LOGIN_RATE_LIMIT_MAX_REQUESTS",
            defaults.per_account.max_requests,
        )?;
        let login_ip_rate_limit = limit(
            "LOGIN_RATE_LIMIT_IP_MAX_REQUESTS",
            defaults.per_ip.max_requests,
        )?;
        let link_rate_limit = limit(
            "LINK_RATE_LIMIT_MAX_REQUESTS",
            defaults.per_link.max_requests,
        )?;
        let ip_lockout_policy = LockoutPolicy {
            max_attempts: parse_var("ADMIN_LOCKOUT_IP_MAX_ATTEMPTS", 50)?,
            ..lockout_policy
        };

        let password_reset_ttl =
            Duration::from_secs(parse_var::<u64>("PASSWORD_RESET_TTL_MINUTES", 30)?.max(1) * 60);

        Ok(Self {
            argon2,
            password_policy,
            lockout_policy,
            ip_lockout_policy,
            session_policy,
            login_rate_limit,
            login_ip_rate_limit,
            link_rate_limit,
            password_reset_ttl,
        })
    }

    /// The sign-in routes' limits: per IP, per account, per link.
    pub fn sign_in_limits(&self) -> SignInLimits {
        SignInLimits {
            per_ip: self.login_ip_rate_limit,
            per_account: self.login_rate_limit,
            per_link: self.link_rate_limit,
        }
    }
}

/// Parse an optional environment variable, falling back to `default` when unset.
fn parse_var<T>(key: &str, default: T) -> Result<T, AuthConfigError>
where
    T: FromStr,
{
    match std::env::var(key) {
        Ok(raw) => raw
            .parse()
            .map_err(|_| AuthConfigError::InvalidValue(key.to_string(), raw)),
        Err(_) => Ok(default),
    }
}

/// Parse a boolean environment variable, accepting `true/false/1/0/yes/no`.
fn parse_bool(key: &str, default: bool) -> Result<bool, AuthConfigError> {
    match std::env::var(key) {
        Ok(raw) => match raw.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(true),
            "false" | "0" | "no" | "off" => Ok(false),
            _ => Err(AuthConfigError::InvalidValue(key.to_string(), raw)),
        },
        Err(_) => Ok(default),
    }
}

/// A malformed authentication configuration value.
#[derive(Debug)]
pub enum AuthConfigError {
    /// A setting was present but could not be parsed.
    InvalidValue(String, String),
}

impl std::fmt::Display for AuthConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidValue(key, value) => write!(f, "invalid {key}: {value:?}"),
        }
    }
}

impl std::error::Error for AuthConfigError {}
