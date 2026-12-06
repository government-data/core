//! The platform's section (decision 0079): the installation's time zone and
//! how long a session lasts.

use std::str::FromStr;
use std::time::Duration;

use auth_gateway::SessionPolicy;

use super::{invalid, PlatformSettings, Section, SettingsError, SettingsService, PLATFORM};

impl SettingsService {
    pub fn platform(&self) -> Section<PlatformSettings> {
        self.read().platform.clone()
    }

    /// Validate, save and apply it: the session durations reach every
    /// session at once (who needs the time zone reads it when it needs it).
    pub async fn save_platform(
        &self,
        mut s: PlatformSettings,
        actor: &str,
    ) -> Result<Section<PlatformSettings>, SettingsError> {
        s.timezone = checked_timezone(&s.timezone)?;
        self.checked_sessions(&s)?;
        let source = self.persist(PLATFORM, &s, actor).await?;
        self.apply_platform(&s);
        let saved = Section { value: s, source };
        self.current.update(|c| c.platform = saved.clone());
        Ok(saved)
    }
}

impl SettingsService {
    /// The session rules `s` asks for: each duration it sets, the server's
    /// for those it leaves at 0.
    fn session_policy(&self, s: &PlatformSettings) -> Option<SessionPolicy> {
        let (_, base) = self.sessions.as_ref()?;
        Some(SessionPolicy {
            idle_timeout: match s.session_idle_minutes {
                0 => base.idle_timeout,
                m => Duration::from_secs(m * 60),
            },
            absolute_timeout: match s.session_max_hours {
                0 => base.absolute_timeout,
                h => Duration::from_secs(h * 3600),
            },
        })
    }

    /// Put the session rules in force (no-op without a session service).
    pub(super) fn apply_platform(&self, s: &PlatformSettings) {
        if let (Some((slot, _)), Some(policy)) = (&self.sessions, self.session_policy(s)) {
            slot.set(policy);
        }
    }

    /// Between 5 minutes and 24 hours idle, 1 and 72 hours at most, and the
    /// idle window no longer than the whole.
    fn checked_sessions(&self, s: &PlatformSettings) -> Result<(), SettingsError> {
        if s.session_idle_minutes != 0 && !(5..=24 * 60).contains(&s.session_idle_minutes) {
            return Err(invalid(
                "session_idle_minutes",
                &texts::tr!("app.settings.sessionIdleRange"),
            ));
        }
        if s.session_max_hours != 0 && !(1..=72).contains(&s.session_max_hours) {
            return Err(invalid(
                "session_max_hours",
                &texts::tr!("app.settings.sessionMaxRange"),
            ));
        }
        if let Some(p) = self.session_policy(s) {
            if p.idle_timeout > p.absolute_timeout {
                return Err(invalid(
                    "session_idle_minutes",
                    &texts::tr!("app.settings.sessionIdleOverMax"),
                ));
            }
        }
        Ok(())
    }
}

/// `name` trimmed, if it is an IANA time zone that `chrono-tz` knows.
pub(super) fn checked_timezone(name: &str) -> Result<String, SettingsError> {
    let name = name.trim();
    if chrono_tz::Tz::from_str(name).is_err() {
        return Err(invalid(
            "timezone",
            &texts::tr!("app.settings.unknownTimezone"),
        ));
    }
    Ok(name.to_string())
}
