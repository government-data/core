//! An in-memory, fixed-window rate limiter for sensitive endpoints (bead
//! authapp-5af1bb).
//!
//! Complements Traefik's edge-wide limit (`infra/traefik/dynamic/middlewares.yml`,
//! `api-ratelimit`) rather than replacing it: Traefik counts every request
//! across the whole API regardless of route or body, which is the right tool
//! for blunt, global protection, but it cannot see the request body — so it
//! cannot limit "attempts against this one account" the way this limiter
//! does. Keyed generically (a caller-chosen string), so the same type serves
//! login-by-IP and login-by-account without duplicating the counter logic per
//! route.
//!
//! In-memory and per-process by design: a defense-in-depth layer behind
//! Traefik's shared, cross-replica limit, not a replacement for it.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// How many requests a key may make per window, and how long that window is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimitConfig {
    /// Requests allowed per key within one window.
    pub max_requests: u32,
    /// The window's duration; it rolls over (resetting the count) once this
    /// much time has passed since it started.
    pub window: Duration,
}

/// The limits of the routes that sign people in (load-test finding #9 of
/// 2026-12-09: an office behind one NAT shares one address).
///
/// - `per_ip`: every attempt from one client address, sized for an office
///   (a few hundred a minute), only against floods;
/// - `per_account`: every attempt at one e-mail, against guessing one
///   person's password (the lockout after failures stays beside it);
/// - `per_link`: an activation or password-reset link, per token, and the
///   reset e-mails asked per address. The links have a limiter of their own,
///   so activating does not count with signing in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignInLimits {
    /// Attempts per client address (sign-in, and separately the links).
    pub per_ip: RateLimitConfig,
    /// Sign-in attempts per submitted e-mail.
    pub per_account: RateLimitConfig,
    /// Uses of one link's token, and reset e-mails asked per address.
    pub per_link: RateLimitConfig,
}

impl SignInLimits {
    /// The defaults over one minute: 300 attempts per client address, 10 per
    /// account, 10 per link.
    pub const fn recommended() -> Self {
        const fn per(max_requests: u32) -> RateLimitConfig {
            RateLimitConfig {
                max_requests,
                window: Duration::from_secs(60),
            }
        }
        Self {
            per_ip: per(300),
            per_account: per(10),
            per_link: per(10),
        }
    }
}

impl From<RateLimitConfig> for SignInLimits {
    /// The same limit on every axis (tests and simple callers).
    fn from(config: RateLimitConfig) -> Self {
        Self {
            per_ip: config,
            per_account: config,
            per_link: config,
        }
    }
}

/// A fixed-window rate limiter keyed by an arbitrary string.
///
/// "Fixed window" (rather than sliding or token-bucket) is a deliberate
/// simplicity choice: it can very slightly over-admit right at a window
/// boundary (up to `2 * max_requests` across two adjacent windows in the
/// worst case), which is an acceptable trade for a defense-in-depth layer
/// behind Traefik's own limit, in exchange for a trivially simple, easily
/// tested implementation.
#[derive(Debug)]
pub struct RateLimiter {
    windows: Mutex<Windows>,
    config: RateLimitConfig,
}

/// The live windows, and when the expired ones were last dropped.
#[derive(Debug, Default)]
struct Windows {
    by_key: HashMap<String, Window>,
    pruned_at: Option<SystemTime>,
}

#[derive(Debug, Clone, Copy)]
struct Window {
    count: u32,
    started_at: SystemTime,
}

impl RateLimiter {
    /// Build a limiter with the given per-key config.
    pub fn new(config: RateLimitConfig) -> Self {
        Self {
            windows: Mutex::new(Windows::default()),
            config,
        }
    }

    /// Record one request for `key` at instant `now`.
    ///
    /// `Ok(())` if `key` is still within its window's limit — including the
    /// request that just consumed the last slot. `Err` once a key's count
    /// would exceed the configured maximum, carrying how long the caller
    /// should wait before its window rolls over.
    pub fn check(&self, key: &str, now: SystemTime) -> Result<(), RateLimitExceeded> {
        let mut windows = self.windows.lock().unwrap();
        // Keys come from requests (addresses, e-mails, tokens): once a
        // window, drop the expired ones so the map does not only grow.
        let due = windows
            .pruned_at
            .is_none_or(|at| now.duration_since(at).unwrap_or_default() >= self.config.window);
        if due {
            let window = self.config.window;
            windows
                .by_key
                .retain(|_, w| now.duration_since(w.started_at).unwrap_or_default() < window);
            windows.pruned_at = Some(now);
        }
        let window = windows.by_key.entry(key.to_string()).or_insert(Window {
            count: 0,
            started_at: now,
        });

        let elapsed = now.duration_since(window.started_at).unwrap_or_default();
        if elapsed >= self.config.window {
            window.count = 0;
            window.started_at = now;
        }

        window.count = window.count.saturating_add(1);
        if window.count > self.config.max_requests {
            let elapsed_in_current_window =
                now.duration_since(window.started_at).unwrap_or_default();
            Err(RateLimitExceeded {
                retry_after: self.config.window.saturating_sub(elapsed_in_current_window),
            })
        } else {
            Ok(())
        }
    }
}

/// A key exceeded its rate limit.
#[derive(Debug, Clone, Copy)]
pub struct RateLimitExceeded {
    /// How long until this key's window rolls over and it may try again.
    pub retry_after: Duration,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(max_requests: u32, window_secs: u64) -> RateLimitConfig {
        RateLimitConfig {
            max_requests,
            window: Duration::from_secs(window_secs),
        }
    }

    #[test]
    fn allows_up_to_the_configured_maximum_per_key() {
        let limiter = RateLimiter::new(config(3, 60));
        let now = SystemTime::UNIX_EPOCH;

        assert!(limiter.check("k", now).is_ok());
        assert!(limiter.check("k", now).is_ok());
        assert!(limiter.check("k", now).is_ok());
    }

    #[test]
    fn rejects_the_request_past_the_maximum() {
        let limiter = RateLimiter::new(config(2, 60));
        let now = SystemTime::UNIX_EPOCH;

        assert!(limiter.check("k", now).is_ok());
        assert!(limiter.check("k", now).is_ok());
        let err = limiter.check("k", now).unwrap_err();
        assert_eq!(err.retry_after, Duration::from_secs(60));
    }

    #[test]
    fn keys_are_independent() {
        let limiter = RateLimiter::new(config(1, 60));
        let now = SystemTime::UNIX_EPOCH;

        assert!(limiter.check("a", now).is_ok());
        assert!(limiter.check("b", now).is_ok());
        assert!(limiter.check("a", now).is_err());
        assert!(limiter.check("b", now).is_err());
    }

    #[test]
    fn window_rollover_resets_the_count() {
        let limiter = RateLimiter::new(config(1, 60));
        let now = SystemTime::UNIX_EPOCH;

        assert!(limiter.check("k", now).is_ok());
        assert!(limiter.check("k", now + Duration::from_secs(59)).is_err());
        // The window has now fully elapsed: the count resets.
        assert!(limiter.check("k", now + Duration::from_secs(60)).is_ok());
    }

    #[test]
    fn expired_windows_are_dropped() {
        let limiter = RateLimiter::new(config(1, 60));
        let now = SystemTime::UNIX_EPOCH;

        for i in 0..100 {
            limiter.check(&format!("k{i}"), now).unwrap();
        }
        assert_eq!(limiter.windows.lock().unwrap().by_key.len(), 100);
        limiter
            .check("other", now + Duration::from_secs(61))
            .unwrap();
        assert_eq!(limiter.windows.lock().unwrap().by_key.len(), 1);
    }

    #[test]
    fn retry_after_reflects_remaining_time_in_the_window() {
        let limiter = RateLimiter::new(config(1, 60));
        let now = SystemTime::UNIX_EPOCH;

        limiter.check("k", now).unwrap();
        let err = limiter
            .check("k", now + Duration::from_secs(20))
            .unwrap_err();
        assert_eq!(err.retry_after, Duration::from_secs(40));
    }
}

#[cfg(test)]
mod overflow_tests {
    use super::*;

    /// A key hammered past `u32::MAX` requests in one window stays refused
    /// (no overflow panic, no wrap back under the limit).
    #[test]
    fn a_count_at_its_ceiling_stays_refused() {
        let limiter = RateLimiter::new(RateLimitConfig {
            max_requests: 3,
            window: Duration::from_secs(60),
        });
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        assert!(limiter.check("k", now).is_ok());
        limiter
            .windows
            .lock()
            .unwrap()
            .by_key
            .get_mut("k")
            .unwrap()
            .count = u32::MAX;
        for _ in 0..3 {
            assert!(limiter.check("k", now).is_err());
        }
    }
}
