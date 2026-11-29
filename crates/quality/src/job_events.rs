//! A quality job's state from the orchestrator's events (decision 0090,
//! ruling 99): a job a person asked for, handed to the orchestrator as a
//! chain ([`crate::chain_starts`]), is running from the first
//! `orchestrator.run.started` of its chain, and done or failed at its
//! `orchestrator.chain.finished` (origin `core-job:<job id>`); a later
//! `chain.finished` of the same job wins, so a failed chain repeated
//! successfully ends done. The events are read in order with the core's
//! own cursor, kept here per topic and version; applying one twice changes
//! nothing. Engine-neutral: any engine the orchestrator runs reports the
//! same events. Only ids and states are read, never a value.

use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use crate::chain_starts::ON_DEMAND;

/// The topic of a run's start, at version 1.
pub const RUN_STARTED: &str = "orchestrator.run.started";
/// The topic of a chain's end, at version 1.
pub const CHAIN_FINISHED: &str = "orchestrator.chain.finished";
/// The version of both.
pub const VERSION: u32 = 1;
/// The origin of a chain the core started for a job.
const CORE_JOB: &str = "core-job:";

/// What an event says of a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobEvent {
    /// A run of the chain started: its job is running.
    RunStarted { chain_id: String },
    /// The chain ended: its job is done (`succeeded`) or failed.
    ChainFinished { job: Uuid, succeeded: bool },
}

/// The event of `topic` with `data`, if it says something of a job the
/// core asked for; `None` for any other (a schedule's chain, a malformed
/// one).
pub fn parse(topic: &str, data: &Value) -> Option<JobEvent> {
    let text = |key: &str| data.get(key).and_then(Value::as_str);
    match topic {
        RUN_STARTED => Some(JobEvent::RunStarted {
            chain_id: text("chain_id").filter(|c| !c.is_empty())?.to_owned(),
        }),
        CHAIN_FINISHED => {
            let job = text("origin")?.strip_prefix(CORE_JOB)?;
            let succeeded = match text("state")? {
                "succeeded" => true,
                "failed" => false,
                _ => return None,
            };
            Some(JobEvent::ChainFinished {
                job: Uuid::parse_str(job).ok()?,
                succeeded,
            })
        }
        _ => None,
    }
}

fn kinds() -> Vec<String> {
    ON_DEMAND.iter().map(|k| (*k).to_owned()).collect()
}

/// Writes what `event` says into the job's row; whether a row changed.
pub async fn apply(pool: &PgPool, event: &JobEvent) -> Result<bool, sqlx::Error> {
    let done = match event {
        JobEvent::RunStarted { chain_id } => {
            sqlx::query(
                "UPDATE quality.jobs j SET state = 'running',
                        started_at = coalesce(j.started_at, now())
                   FROM quality.chain_starts c
                  WHERE c.chain_id = $1 AND c.job = j.id
                    AND j.state = 'queued' AND j.kind = ANY($2)",
            )
            .bind(chain_id)
            .bind(kinds())
            .execute(pool)
            .await?
        }
        JobEvent::ChainFinished { job, succeeded } => {
            let (state, error) = if *succeeded {
                ("done", None)
            } else {
                ("failed", Some("engine"))
            };
            sqlx::query(
                "UPDATE quality.jobs SET state = $2, error = $3,
                        started_at = coalesce(started_at, now()), finished_at = now()
                  WHERE id = $1 AND kind = ANY($4)
                    AND (state IS DISTINCT FROM $2 OR error IS DISTINCT FROM $3)",
            )
            .bind(job)
            .bind(state)
            .bind(error)
            .bind(kinds())
            .execute(pool)
            .await?
        }
    };
    Ok(done.rows_affected() > 0)
}

/// Where the core has read `topic` at `version` to; 0 when it never has.
pub async fn cursor(pool: &PgPool, topic: &str, version: u32) -> Result<i64, sqlx::Error> {
    let seq: Option<i64> = sqlx::query_scalar(
        "SELECT seq FROM quality.event_cursors WHERE topic = $1 AND version = $2",
    )
    .bind(topic)
    .bind(i32::try_from(version).unwrap_or(i32::MAX))
    .fetch_optional(pool)
    .await?;
    Ok(seq.unwrap_or(0))
}

/// The core has applied `topic` at `version` up to `seq`; it never goes
/// back.
pub async fn confirm(
    pool: &PgPool,
    topic: &str,
    version: u32,
    seq: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO quality.event_cursors (topic, version, seq) VALUES ($1, $2, $3)
         ON CONFLICT (tenant_id, topic, version)
         DO UPDATE SET seq = greatest(quality.event_cursors.seq, EXCLUDED.seq),
                       updated_at = now()",
    )
    .bind(topic)
    .bind(i32::try_from(version).unwrap_or(i32::MAX))
    .bind(seq)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const JOB: &str = "0b9c6a1e-0000-4000-8000-000000000201";

    #[test]
    fn only_a_core_jobs_chain_and_a_known_state_say_something() {
        assert_eq!(
            parse(RUN_STARTED, &json!({ "run_id": "r", "chain_id": "c-1" })),
            Some(JobEvent::RunStarted {
                chain_id: "c-1".into()
            })
        );
        assert_eq!(parse(RUN_STARTED, &json!({ "run_id": "r" })), None);
        let finished = |origin: &str, state: &str| {
            parse(
                CHAIN_FINISHED,
                &json!({ "chain_id": "c-1", "state": state, "origin": origin }),
            )
        };
        assert_eq!(
            finished(&format!("core-job:{JOB}"), "failed"),
            Some(JobEvent::ChainFinished {
                job: Uuid::parse_str(JOB).unwrap(),
                succeeded: false
            })
        );
        assert_eq!(finished("core:s-1:1764000000", "succeeded"), None);
        assert_eq!(finished("core-job:not-a-uuid", "succeeded"), None);
        assert_eq!(finished(&format!("core-job:{JOB}"), "lost"), None);
        assert_eq!(parse("orchestrator.run.finished", &json!({})), None);
    }
}
