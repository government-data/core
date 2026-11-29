//! A `maintain` compiled for Trino (decision 0090, point 6.5; rulings 122
//! to 125): a dataset's, from its mapping's two tables at the catalog's
//! `main`, or gold's for a job with no dataset, each with what
//! PostgreSQL says to do.

use quality::bundle::Bundle;
use quality::bundle_api::CompileRefused;
use quality_jobs::{Job, MaintainInput};

use super::{facts, lake, refused, TrinoJobs};

impl TrinoJobs {
    pub(super) async fn maintain(&self, j: Job<'_>) -> Result<Bundle, CompileRefused> {
        let found = quality::maintain_run::facts(&self.pool, j.dataset)
            .await
            .map_err(facts)?;
        let Some(dataset) = j.dataset else {
            return quality_jobs::maintain_gold(&j, &found).map_err(refused);
        };
        let (mapping, commit) = self.mapping(dataset).await?;
        let (bronze_ns, bronze_table) = quality::layers::bronze(&mapping);
        let (silver_ns, silver_table) =
            quality::layers::silver(&mapping).ok_or(CompileRefused("no_silver"))?;
        let j = Job {
            catalog_commit: Some(&commit),
            ..j
        };
        let input = MaintainInput {
            bronze: lake(bronze_ns, bronze_table),
            silver: lake(silver_ns, silver_table),
            facts: &found,
        };
        quality_jobs::maintain(&j, &input).map_err(refused)
    }
}
