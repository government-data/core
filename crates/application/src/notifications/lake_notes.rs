//! The lake's long work in the bell (decision 0113, slice 3), the core's
//! own producer. Every key is `core:lake:<what>:<name>`; who sees them is
//! whoever may manage the machines (`admin:ManageMachines` on `*`, the
//! administrators included); each links to Settings → Lake.
//!
//! | Key | Running | Ends |
//! |---|---|---|
//! | `core:lake:layers:<bucket>` | a data bucket marked for layers: the lake prepares it (2 of 4), the platform makes its catalogs (3 of 4) | `done` once its table catalog holds tables; `failed` when the lake refused it; removed when unmarked meanwhile |
//! | `core:lake:drbd-sync:<machine>` | the copy on the machine is written (DRBD SyncTarget), its percent | `done` up to date; `failed` taken out or its disk failed before that |
//! | `core:lake:move:<id>` | the move into pools: planned, replicating, frozen (1–3 of 4) | `done` switched; `notice` abandoned |
//! | `core:lake:pool-add:<pool>` | a pool planned, waiting for its machines | `done` once it formed |
//! | `core:lake:pool-out:<pool>` | its decommission (objects moving, then complete: a person removes it), then leaving | `done` once out; `failed` the lake's decommission failed; `notice` canceled |
//! | `core:lake:rebalance` | a rebalance runs, what moved | `done` finished or stopped |
//!
//! An operation is written `running` whenever the lake shows it under way;
//! its end only onto a row kept `running` (the producer reads which), so an
//! old move or a copy always up to date never shows. Pure: the round
//! (`machines::lake_notices`) reads the lake and writes only what changed.

use domain::notifications::{
    fact_value, Audience, Fact, FactKind, NotificationChange, NotificationKey, NotificationState,
    NotificationWrite, Progress, Texts, DETAIL_MAX,
};
use texts::Language;

/// Every lake notification's key starts so.
pub const LAKE_KEY_PREFIX: &str = "core:lake:";

/// Where every lake notification leads.
pub(crate) const LAKE_PAGE: &str = "/settings/lake";

/// The texts of `app.notifications.lake.<key>` with `values`.
fn both(key: &str, values: &[(&str, String)]) -> Texts {
    let key = format!("app.notifications.lake.{key}");
    Texts {
        es: texts::text_in(Language::Es, &key, values),
        en: texts::text_in(Language::En, &key, values),
    }
}

fn fact(label: &str, value: &str) -> Option<Fact> {
    Some(Fact {
        label: both(label, &[]),
        value: fact_value(value)?,
        kind: FactKind::Text,
    })
}

/// A text of the lake's own words (an error), the same in both languages.
fn verbatim(text: &str) -> Option<Texts> {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .take(DETAIL_MAX)
        .collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| Texts {
        es: clean.to_string(),
        en: clean.to_string(),
    })
}

/// A key part: `[A-Za-z0-9._~-]`, others `_`, at most 100.
fn part(name: &str) -> String {
    let p: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._~-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .take(100)
        .collect();
    if p.is_empty() {
        "_".into()
    } else {
        p
    }
}

/// `core:lake:<what>:<name>` (`core:lake:<what>` without a name).
#[must_use]
pub(crate) fn lake_key(what: &str, name: Option<&str>) -> NotificationKey {
    let raw = match name {
        Some(n) => format!("{LAKE_KEY_PREFIX}{what}:{}", part(n)),
        None => format!("{LAKE_KEY_PREFIX}{what}"),
    };
    NotificationKey::parse("core", &raw).expect("a lake key is well formed")
}

/// What a lake notification says, before it is a write.
struct Note {
    state: NotificationState,
    title: Texts,
    detail: Option<Texts>,
    progress: Option<Progress>,
    facts: Vec<Fact>,
}

impl Note {
    fn new(state: NotificationState, title: Texts) -> Self {
        Self {
            state,
            title,
            detail: None,
            progress: None,
            facts: Vec::new(),
        }
    }

    fn stage(mut self, stage: Texts, step: Option<(u32, u32)>) -> Self {
        self.progress =
            Progress::checked(Some(stage), step.map(|(n, _)| n), step.map(|(_, m)| m)).ok();
        self
    }

    fn detail(mut self, detail: Option<Texts>) -> Self {
        self.detail = detail;
        self
    }

    fn facts(mut self, facts: impl IntoIterator<Item = Option<Fact>>) -> Self {
        self.facts = facts.into_iter().flatten().collect();
        self
    }

    fn write(self, key: NotificationKey) -> NotificationChange {
        NotificationChange::Upsert(Box::new(NotificationWrite {
            key,
            state: self.state,
            title: self.title,
            detail: self.detail,
            progress: self.progress,
            link: Some(LAKE_PAGE.to_string()),
            facts: self.facts,
            audience: Audience::Permission {
                action: iam::catalog::MANAGE_MACHINES.to_string(),
                resource: "*".to_string(),
            },
        }))
    }
}

/// An end or a step written only onto a row kept `running`.
fn when_running(running: bool, change: NotificationChange) -> Option<NotificationChange> {
    running.then_some(change)
}

// ── Layers ──────────────────────────────────────────────────────────────

/// Where a bucket marked for layers is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LayersStep {
    /// Marked: the lake makes it a table bucket with its engine's user.
    TellingLake,
    /// The lake refused (its words).
    LakeRefused(String),
    /// The lake made it: the platform makes its catalogs.
    WaitingCatalogs,
    /// Its table catalog holds tables (namespaces named).
    Ready(Vec<String>),
    /// Unmarked meanwhile.
    Unmarked,
}

/// A bucket marked for layers: its four stages are the ones quality's
/// files page shows (data bucket, marked, catalogs queued, made); the core
/// sees the first two and the end.
#[must_use]
pub(crate) fn layers_note(
    bucket: &str,
    step: &LayersStep,
    running: bool,
) -> Option<NotificationChange> {
    let key = lake_key("layers", Some(bucket));
    let b = || vec![("bucket", bucket.to_string())];
    let catalogs = auth_gateway::layer_catalogs(bucket).join(", ");
    let facts = || [fact("factBucket", bucket), fact("factCatalogs", &catalogs)];
    Some(match step {
        LayersStep::TellingLake => {
            Note::new(NotificationState::Running, both("layersRunning", &b()))
                .stage(both("layersLake", &[]), Some((2, 4)))
                .facts(facts())
                .write(key)
        }
        LayersStep::WaitingCatalogs => {
            Note::new(NotificationState::Running, both("layersRunning", &b()))
                .stage(both("layersCatalogs", &[]), Some((3, 4)))
                .detail(Some(both("layersCatalogsDetail", &[])))
                .facts(facts())
                .write(key)
        }
        LayersStep::LakeRefused(why) => {
            Note::new(NotificationState::Failed, both("layersFailed", &b()))
                .detail(verbatim(why))
                .facts(facts())
                .write(key)
        }
        LayersStep::Ready(namespaces) => {
            let ns = namespaces.join(", ");
            return when_running(
                running,
                Note::new(NotificationState::Done, both("layersDone", &b()))
                    .facts([
                        fact("factBucket", bucket),
                        fact("factCatalogs", &catalogs),
                        fact("factNamespaces", &ns),
                    ])
                    .write(key),
            );
        }
        LayersStep::Unmarked => {
            return when_running(running, NotificationChange::Remove(key));
        }
    })
}

// ── DRBD copies ─────────────────────────────────────────────────────────

/// A lake machine's copy as its last fresh report says.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CopyState {
    /// Being written: how far, 0 to 100.
    Syncing(f64),
    /// Whole.
    UpToDate,
    /// Its disk failed or left (`Failed`, `Diskless`).
    DiskLost(String),
    /// Taken out of the lake (leaving, left, or no longer a node).
    Removed,
    /// Anything else, or not known now (a silent machine): nothing said.
    Other,
}

/// A copy of the lake written on `machine` (DRBD SyncTarget).
#[must_use]
pub(crate) fn copy_note(
    machine: &str,
    state: &CopyState,
    running: bool,
) -> Option<NotificationChange> {
    let key = lake_key("drbd-sync", Some(machine));
    let m = || vec![("machine", machine.to_string())];
    let facts = || [fact("factMachine", machine)];
    match state {
        CopyState::Syncing(pct) => {
            let pct = pct.clamp(0.0, 100.0);
            // Whole percents as steps (1 to 99): the bar moves with it.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let step = (pct.floor() as u32).clamp(1, 99);
            Some(
                Note::new(NotificationState::Running, both("copyRunning", &m()))
                    .stage(
                        both("copyStage", &[("percent", format!("{pct:.1}"))]),
                        Some((step, 100)),
                    )
                    .facts(facts())
                    .write(key),
            )
        }
        CopyState::UpToDate => when_running(
            running,
            Note::new(NotificationState::Done, both("copyDone", &m()))
                .facts(facts())
                .write(key),
        ),
        CopyState::DiskLost(disk) => when_running(
            running,
            Note::new(NotificationState::Failed, both("copyFailed", &m()))
                .facts([fact("factMachine", machine), fact("factDisk", disk)])
                .write(key),
        ),
        CopyState::Removed => when_running(
            running,
            Note::new(NotificationState::Failed, both("copyRemoved", &m()))
                .facts(facts())
                .write(key),
        ),
        CopyState::Other => None,
    }
}

// ── The move into pools ─────────────────────────────────────────────────

/// The move as kept (`auth_gateway::LakeMove`), in plain words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MoveFacts {
    pub id: String,
    pub pool: String,
    /// `planned`, `replicating`, `frozen`, `switched`, `done`, `aborted`.
    pub state: String,
    /// What the last comparison found.
    pub progress: Option<String>,
    /// The last step's error, until a step passes.
    pub error: Option<String>,
}

/// The lake's move into the pool.
#[must_use]
pub(crate) fn move_note(m: &MoveFacts, running: bool) -> Option<NotificationChange> {
    let key = lake_key("move", Some(&m.id));
    let p = || vec![("pool", m.pool.clone())];
    let detail = || {
        let lines: Vec<String> = [
            m.progress.clone(),
            m.error
                .as_ref()
                .map(|e| format!("{}: {e}", both("lastError", &[]).es)),
        ]
        .into_iter()
        .flatten()
        .collect();
        let lines_en: Vec<String> = [
            m.progress.clone(),
            m.error
                .as_ref()
                .map(|e| format!("{}: {e}", both("lastError", &[]).en)),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!lines.is_empty()).then(|| Texts {
            es: cut(&lines.join("\n")),
            en: cut(&lines_en.join("\n")),
        })
    };
    let facts = || [fact("factPool", &m.pool)];
    let step = |n: u32, stage: &str| {
        Some(
            Note::new(NotificationState::Running, both("moveRunning", &p()))
                .stage(both(stage, &p()), Some((n, 4)))
                .detail(detail())
                .facts(facts())
                .write(key.clone()),
        )
    };
    match m.state.as_str() {
        "planned" => step(1, "movePlanned"),
        "replicating" => step(2, "moveReplicating"),
        "frozen" => step(3, "moveFrozen"),
        "switched" | "done" => when_running(
            running,
            Note::new(NotificationState::Done, both("moveDone", &p()))
                .detail(Some(both("moveDoneDetail", &[])))
                .facts(facts())
                .write(key.clone()),
        ),
        "aborted" => when_running(
            running,
            Note::new(NotificationState::Notice, both("moveAborted", &p()))
                .detail(Some(both("moveAbortedDetail", &[])))
                .facts(facts())
                .write(key.clone()),
        ),
        _ => None,
    }
}

fn cut(s: &str) -> String {
    s.chars().take(DETAIL_MAX).collect()
}

// ── Pools ───────────────────────────────────────────────────────────────

/// A pool's plan, not formed yet: why it waits (the layout's words).
#[must_use]
pub(crate) fn pool_add_note(
    pool: &str,
    waiting: Option<&str>,
    formed: bool,
    running: bool,
) -> Option<NotificationChange> {
    let key = lake_key("pool-add", Some(pool));
    let p = || vec![("pool", pool.to_string())];
    if formed {
        return when_running(
            running,
            Note::new(NotificationState::Done, both("poolAddDone", &p()))
                .detail(Some(both("poolAddDoneDetail", &[])))
                .facts([fact("factPool", pool)])
                .write(key),
        );
    }
    Some(
        Note::new(NotificationState::Running, both("poolAddRunning", &p()))
            .stage(both("poolAddWaiting", &[]), Some((1, 2)))
            .facts([
                fact("factPool", pool),
                waiting.and_then(|w| fact("factWaiting", w)),
            ])
            .write(key),
    )
}

/// Where a pool taken out of the lake is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PoolOutStep {
    /// RustFS moves its objects onto the other pools (what moved, failed).
    Moving {
        objects: u64,
        bytes: u64,
        failed: u64,
    },
    /// Every object moved: a person removes it in Settings → Lake.
    Complete,
    /// The lake says the decommission failed.
    Failed,
    /// Leaving: writes paused, its catalog kept and made again (the last
    /// step's error, if any).
    Leaving(Option<String>),
    /// Out of the lake.
    Left,
    /// Its decommission was canceled: it serves again.
    Canceled,
    /// Not known now (the lake did not answer): nothing said.
    Unknown,
}

/// A pool taken out of the lake.
#[must_use]
pub(crate) fn pool_out_note(
    pool: &str,
    step: &PoolOutStep,
    running: bool,
) -> Option<NotificationChange> {
    let key = lake_key("pool-out", Some(pool));
    let p = || vec![("pool", pool.to_string())];
    let title = || both("poolOutRunning", &p());
    let facts = || vec![fact("factPool", pool)];
    match step {
        PoolOutStep::Moving {
            objects,
            bytes,
            failed,
        } => Some(
            Note::new(NotificationState::Running, title())
                .stage(both("poolOutMoving", &[]), Some((1, 3)))
                .facts(
                    facts()
                        .into_iter()
                        .chain([
                            fact("factObjectsMoved", &objects.to_string()),
                            fact("factBytesMoved", &human_bytes(*bytes)),
                            (*failed > 0)
                                .then(|| fact("factObjectsFailed", &failed.to_string()))
                                .flatten(),
                        ])
                        .collect::<Vec<_>>(),
                )
                .write(key),
        ),
        PoolOutStep::Complete => Some(
            Note::new(NotificationState::Running, title())
                .stage(both("poolOutComplete", &[]), Some((2, 3)))
                .detail(Some(both("poolOutCompleteDetail", &[])))
                .facts(facts())
                .write(key),
        ),
        PoolOutStep::Leaving(error) => Some(
            Note::new(NotificationState::Running, title())
                .stage(both("poolOutLeaving", &[]), Some((3, 3)))
                .detail(error.as_deref().and_then(verbatim))
                .facts(facts())
                .write(key),
        ),
        PoolOutStep::Failed => Some(
            Note::new(NotificationState::Failed, both("poolOutFailed", &p()))
                .facts(facts())
                .write(key),
        ),
        PoolOutStep::Left => when_running(
            running,
            Note::new(NotificationState::Done, both("poolOutDone", &p()))
                .detail(Some(both("poolOutDoneDetail", &[])))
                .facts(facts())
                .write(key),
        ),
        PoolOutStep::Canceled => when_running(
            running,
            Note::new(NotificationState::Notice, both("poolOutCanceled", &p()))
                .facts(facts())
                .write(key),
        ),
        PoolOutStep::Unknown => None,
    }
}

/// A rebalance as the lake says it: running, and what moved per pool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RebalanceFacts {
    pub running: bool,
    /// A person stopped it.
    pub stopped: bool,
    pub objects: u64,
    pub bytes: u64,
}

/// The lake's rebalance across its pools.
#[must_use]
pub(crate) fn rebalance_note(r: &RebalanceFacts, running: bool) -> Option<NotificationChange> {
    let key = lake_key("rebalance", None);
    let facts = || {
        [
            fact("factObjectsMoved", &r.objects.to_string()),
            fact("factBytesMoved", &human_bytes(r.bytes)),
        ]
    };
    if r.running {
        return Some(
            Note::new(NotificationState::Running, both("rebalanceRunning", &[]))
                .stage(both("rebalanceStage", &[]), None)
                .facts(facts())
                .write(key),
        );
    }
    let title = if r.stopped {
        "rebalanceStopped"
    } else {
        "rebalanceDone"
    };
    when_running(
        running,
        Note::new(NotificationState::Done, both(title, &[]))
            .facts(facts())
            .write(key),
    )
}

/// Bytes in the largest whole unit (`1.5 GiB`), the same in both
/// languages.
fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    #[allow(clippy::cast_precision_loss)]
    let mut v = n as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
#[path = "lake_notes_tests.rs"]
mod tests;
