//! Orders for the update agent from Settings → Entity configuration (core
//! decision 0114): a configuration release uploaded in the browser (the
//! agent verifies it and sends it to the catalog's module to be loaded in
//! stages) or a seed of the applied release with the passwords typed in
//! the page.
//!
//! **In memory only**, as the role secrets: an order waits for the agent's
//! next round (`GET /updater/v1/config-orders/next`, one at a time); its
//! archive and passwords are handed once and dropped when taken, and every
//! queued order is dropped after [`QUEUED_FOR`]. The outcome the agent
//! reports (`PUT …/{id}`) is kept for the page with the last
//! [`KEPT`] orders. An API restart forgets them all: the page says so.
//! Nothing here is written or logged but ids, kinds, names and outcomes.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use base64::Engine as _;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};

use super::{UpdatesError, UpdatesService};

/// The largest archive taken from the page.
pub const MAX_ARCHIVE: usize = 32 * 1024 * 1024;
/// How long an order waits for the agent before it is dropped.
pub(super) const QUEUED_FOR: Duration = Duration::from_secs(30 * 60);
/// How long a taken order may go without an outcome before it reads lost.
pub(super) const TAKEN_FOR: Duration = Duration::from_secs(2 * 3600);
/// The orders kept for the page.
pub(super) const KEPT: usize = 20;
/// The orders queued at once.
const MAX_QUEUED: usize = 4;

/// A seed's passwords: dropped once handed, never logged.
#[derive(Clone, Default)]
pub struct SeedPasswords {
    pub sql_password: String,
    pub reader_password: String,
}

impl std::fmt::Debug for SeedPasswords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SeedPasswords([redacted])")
    }
}

/// What a seed asks (the agent checks every field again).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SeedOptions {
    pub server: String,
    pub port: Option<u16>,
    pub sql_user: Option<String>,
    pub reader: Option<String>,
    pub source: Option<String>,
    pub until: Option<u32>,
    pub dry_run: bool,
}

/// A new order.
#[derive(Debug, Clone)]
pub enum NewConfigOrder {
    Upload {
        name: String,
        archive: Vec<u8>,
        sums: String,
    },
    Seed {
        options: SeedOptions,
        passwords: SeedPasswords,
    },
}

impl NewConfigOrder {
    /// An upload whose archive came in base64; `None` when it does not read.
    pub fn upload_base64(name: String, archive: &str, sums: String) -> Option<Self> {
        let archive = base64::engine::general_purpose::STANDARD
            .decode(archive.trim())
            .ok()?;
        Some(Self::Upload {
            name,
            archive,
            sums,
        })
    }
}

/// Where an order stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderState {
    Queued,
    Taken,
    Done,
    Failed,
    /// Not taken within [`QUEUED_FOR`]: dropped with its passwords.
    Expired,
    /// Taken, no outcome within [`TAKEN_FOR`].
    Lost,
}

impl OrderState {
    pub fn name(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Taken => "taken",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Expired => "expired",
            Self::Lost => "lost",
        }
    }
}

/// An order as the page lists it: no archive, no password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigOrderView {
    pub id: String,
    /// `upload` or `seed`.
    pub kind: &'static str,
    /// The person's e-mail.
    pub by: String,
    pub at: DateTime<Utc>,
    pub state: OrderState,
    /// An upload: the archive's name.
    pub name: Option<String>,
    /// A seed: what it asked.
    pub seed: Option<SeedOptions>,
    pub version: Option<String>,
    pub detail: String,
    pub lines: Vec<String>,
    pub taken_at: Option<DateTime<Utc>>,
    pub done_at: Option<DateTime<Utc>>,
}

/// What the agent reports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrderOutcome {
    pub ok: bool,
    pub version: Option<String>,
    pub detail: String,
    pub lines: Vec<String>,
}

#[derive(Debug)]
struct Order {
    view: ConfigOrderView,
    /// Handed once, then `None`.
    payload: Option<NewConfigOrder>,
}

/// The orders held, shared by every clone of the service.
#[derive(Default, Clone)]
pub(super) struct Held(Arc<RwLock<Vec<Order>>>);

static NEXT: AtomicU64 = AtomicU64::new(1);

fn new_id(now: DateTime<Utc>) -> String {
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("co-{}-{n}", now.timestamp_millis())
}

fn plain(s: &str, extra: &[char]) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(&c))
}

fn invalid(field: &'static str, why: &str) -> UpdatesError {
    UpdatesError::Invalid(field, why.to_string())
}

/// The order's fields checked (the agent checks them again).
fn check(order: &NewConfigOrder) -> Result<(), UpdatesError> {
    match order {
        NewConfigOrder::Upload {
            name,
            archive,
            sums,
        } => {
            if !plain(name, &['.', '-', '_']) || !name.ends_with(".tar.gz") {
                return Err(invalid(
                    "archive",
                    "a release archive (configuration-<version>.tar.gz)",
                ));
            }
            if archive.is_empty() || archive.len() > MAX_ARCHIVE {
                return Err(invalid("archive", "an archive of 32 MiB at most"));
            }
            if sums.is_empty() || sums.len() > 64 * 1024 || !sums.contains(name.as_str()) {
                return Err(invalid("sums", "the SHA256SUMS that names the archive"));
            }
        }
        NewConfigOrder::Seed { options, passwords } => {
            if !plain(&options.server, &['.', '-', '_', ':']) {
                return Err(invalid("server", "an address (name or IP), nothing else"));
            }
            for (field, v) in [
                ("sql_user", &options.sql_user),
                ("reader", &options.reader),
                ("source", &options.source),
            ] {
                if v.as_deref()
                    .is_some_and(|v| !v.is_empty() && !plain(v, &['_']))
                {
                    return Err(invalid(field, "letters, digits and «_» only"));
                }
            }
            if passwords.sql_password.is_empty() {
                return Err(invalid("sql_password", "the SQL login's password"));
            }
            if passwords.reader_password.is_empty() {
                return Err(invalid("reader_password", "the reader's password"));
            }
            if passwords.sql_password.len() > 512 || passwords.reader_password.len() > 512 {
                return Err(invalid(
                    "sql_password",
                    "a password of 512 characters at most",
                ));
            }
        }
    }
    Ok(())
}

impl Held {
    /// Queued orders past their time dropped, taken ones past theirs lost.
    fn age(orders: &mut [Order], now: DateTime<Utc>) {
        let queued = chrono::Duration::from_std(QUEUED_FOR).unwrap_or_default();
        let taken = chrono::Duration::from_std(TAKEN_FOR).unwrap_or_default();
        for o in orders.iter_mut() {
            match o.view.state {
                OrderState::Queued if now - o.view.at > queued => {
                    o.view.state = OrderState::Expired;
                    o.payload = None;
                }
                OrderState::Taken if o.view.taken_at.is_some_and(|t| now - t > taken) => {
                    o.view.state = OrderState::Lost;
                }
                _ => {}
            }
        }
    }
}

impl UpdatesService {
    /// An order queued for the agent; how the page lists it.
    pub fn queue_config_order(
        &self,
        order: NewConfigOrder,
        by: &str,
        now: DateTime<Utc>,
    ) -> Result<ConfigOrderView, UpdatesError> {
        check(&order)?;
        let mut orders = self
            .config_orders
            .0
            .write()
            .map_err(|_| UpdatesError::Unavailable("config orders".into()))?;
        Held::age(&mut orders, now);
        let queued = orders
            .iter()
            .filter(|o| o.view.state == OrderState::Queued)
            .count();
        if queued >= MAX_QUEUED {
            return Err(UpdatesError::Conflict("config_orders_queued".into()));
        }
        let (kind, name, seed) = match &order {
            NewConfigOrder::Upload { name, .. } => ("upload", Some(name.clone()), None),
            NewConfigOrder::Seed { options, .. } => ("seed", None, Some(options.clone())),
        };
        let view = ConfigOrderView {
            id: new_id(now),
            kind,
            by: by.to_string(),
            at: now,
            state: OrderState::Queued,
            name,
            seed,
            version: None,
            detail: String::new(),
            lines: Vec::new(),
            taken_at: None,
            done_at: None,
        };
        orders.push(Order {
            view: view.clone(),
            payload: Some(order),
        });
        let over = orders.len().saturating_sub(KEPT);
        if over > 0 {
            // Never drop a queued or taken order to make room.
            let mut dropped = 0;
            orders.retain(|o| {
                let old = matches!(
                    o.view.state,
                    OrderState::Done | OrderState::Failed | OrderState::Expired | OrderState::Lost
                );
                if old && dropped < over {
                    dropped += 1;
                    false
                } else {
                    true
                }
            });
        }
        Ok(view)
    }

    /// The orders, newest first.
    pub fn config_orders(&self, now: DateTime<Utc>) -> Vec<ConfigOrderView> {
        let Ok(mut orders) = self.config_orders.0.write() else {
            return Vec::new();
        };
        Held::age(&mut orders, now);
        orders.iter().rev().map(|o| o.view.clone()).collect()
    }

    /// The oldest queued order, taken: its body for the agent (with its
    /// archive or passwords, dropped here now); `None` when none waits.
    pub fn take_config_order(&self, now: DateTime<Utc>) -> Option<Value> {
        let mut orders = self.config_orders.0.write().ok()?;
        Held::age(&mut orders, now);
        let o = orders
            .iter_mut()
            .find(|o| o.view.state == OrderState::Queued)?;
        let payload = o.payload.take()?;
        o.view.state = OrderState::Taken;
        o.view.taken_at = Some(now);
        let mut body = json!({ "id": o.view.id, "kind": o.view.kind, "by": o.view.by });
        match payload {
            NewConfigOrder::Upload {
                name,
                archive,
                sums,
            } => {
                body["name"] = json!(name);
                body["archive"] = json!(base64::engine::general_purpose::STANDARD.encode(archive));
                body["sums"] = json!(sums);
            }
            NewConfigOrder::Seed { options, passwords } => {
                body["seed"] = json!({
                    "server": options.server,
                    "port": options.port,
                    "sql_user": options.sql_user,
                    "reader": options.reader,
                    "source": options.source,
                    "until": options.until,
                    "dry_run": options.dry_run,
                });
                body["passwords"] = json!({
                    "sql_password": passwords.sql_password,
                    "reader_password": passwords.reader_password,
                });
            }
        }
        Some(body)
    }

    /// What a taken order ended in.
    pub fn config_order_done(
        &self,
        id: &str,
        outcome: OrderOutcome,
        now: DateTime<Utc>,
    ) -> Result<ConfigOrderView, UpdatesError> {
        let mut orders = self
            .config_orders
            .0
            .write()
            .map_err(|_| UpdatesError::Unavailable("config orders".into()))?;
        let o = orders
            .iter_mut()
            .find(|o| o.view.id == id)
            .ok_or_else(|| invalid("id", "no such order"))?;
        if !matches!(o.view.state, OrderState::Taken | OrderState::Lost) {
            return Err(UpdatesError::Conflict("config_order_not_taken".into()));
        }
        o.view.state = if outcome.ok {
            OrderState::Done
        } else {
            OrderState::Failed
        };
        o.view.version = outcome.version.filter(|v| plain(v, &['.', '-', '+']));
        o.view.detail = outcome.detail.chars().take(2000).collect();
        o.view.lines = outcome
            .lines
            .into_iter()
            .rev()
            .take(200)
            .rev()
            .map(|l| l.chars().take(400).collect())
            .collect();
        o.view.done_at = Some(now);
        Ok(o.view.clone())
    }
}

#[cfg(test)]
#[path = "config_orders_tests.rs"]
mod tests;
