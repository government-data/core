//! A `maintain` job's statements (decision 0090, point 6.5; rulings 122
//! to 125), all on the maintenance catalog, which only `job_maint_*` users
//! are granted: `optimize` by partition with Trino's default threshold, a
//! superseded load counted and its partition deleted, a run's old scratch
//! rows counted and deleted. Verified on Trino 484 over RustFS 1.0.5
//! (`tools/verify/trino_maintain_jobs.sh` in the orchestrator).

use quality_rules_sql::{quote_text, Cut};

use crate::loads::LOAD;
use crate::read::TablePath;
use crate::{quoted, Error, Statement};

/// The maintenance catalog over the same warehouse (point 6.4).
pub const MAINT_CATALOG: &str = "lake_maint";
/// `optimize`'s `file_size_threshold`: Trino's default (ruling 122).
pub const FILE_SIZE_THRESHOLD: &str = "100MB";
/// The columns `optimize` answers, as Trino names and types them.
pub const OPTIMIZE_COLUMNS: [(&str, &str); 2] =
    [("metric_name", "varchar"), ("metric_value", "bigint")];

fn plain(sql: String) -> Statement {
    Statement { sql }
}

fn optimize(table: &str, filter: &str) -> Statement {
    plain(format!(
        "ALTER TABLE {table} EXECUTE optimize(file_size_threshold => '{FILE_SIZE_THRESHOLD}') \
         WHERE {filter}"
    ))
}

/// A bronze or silver table's `optimize` of one cut's partitions.
pub fn optimize_cut(t: &TablePath, cut: &Cut) -> Result<Statement, Error> {
    Ok(optimize(&t.sql()?, &format!("cut = {}", cut.literal())))
}

/// A gold table's `optimize` of one dataset's partitions, of one cut if
/// the table is partitioned by cut.
pub fn optimize_gold(table: &str, dataset: &str, cut: Option<&Cut>) -> Result<Statement, Error> {
    let t = format!(
        "{}.{}.{}",
        quoted(MAINT_CATALOG)?,
        quoted("quality_gold")?,
        quoted(table)?
    );
    let mut filter = format!("dataset = {}", quote_text(dataset)?);
    if let Some(c) = cut {
        filter.push_str(&format!(" AND cut = {}", c.literal()));
    }
    Ok(optimize(&t, &filter))
}

/// A load's rows in one cut of `t`, counted before its delete.
pub fn count_load(t: &TablePath, cut: &Cut, load: &str) -> Result<Statement, Error> {
    Ok(plain(format!(
        "SELECT count(*) FROM {} WHERE cut = {} AND {LOAD} = {}",
        t.sql()?,
        cut.literal(),
        quote_text(load)?
    )))
}

fn scratch() -> Result<String, Error> {
    Ok(format!(
        "{}.{}.{}",
        quoted(MAINT_CATALOG)?,
        quoted("quality_scratch")?,
        quoted("record_icd")?
    ))
}

/// A run's scratch rows left behind (point 8.4), as the dataset's
/// maintenance user sees them (its row filter keeps its dataset's).
pub fn count_scratch(run: &str) -> Result<Statement, Error> {
    Ok(plain(format!(
        "SELECT count(*) FROM {} WHERE job_id = {}",
        scratch()?,
        quote_text(run)?
    )))
}

/// Deletes a run's scratch rows, by partition.
pub fn delete_scratch(run: &str) -> Result<Statement, Error> {
    Ok(plain(format!(
        "DELETE FROM {} WHERE job_id = {}",
        scratch()?,
        quote_text(run)?
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bronze() -> TablePath {
        TablePath {
            catalog: MAINT_CATALOG.into(),
            namespace: "loans_bronze".into(),
            table: "loans".into(),
        }
    }

    #[test]
    fn optimize_runs_by_partition_with_the_default_threshold() {
        let cut = Cut::parse("2026-10-31").unwrap();
        assert_eq!(
            optimize_cut(&bronze(), &cut).unwrap().sql,
            "ALTER TABLE \"lake_maint\".\"loans_bronze\".\"loans\" EXECUTE \
             optimize(file_size_threshold => '100MB') WHERE cut = DATE '2026-10-31'"
        );
        assert!(optimize_gold("rule_results", "loans", Some(&cut))
            .unwrap()
            .sql
            .ends_with("WHERE dataset = 'loans' AND cut = DATE '2026-10-31'"));
        assert!(optimize_gold("run_summary", "o'b", None)
            .unwrap()
            .sql
            .starts_with("ALTER TABLE \"lake_maint\".\"quality_gold\".\"run_summary\""));
    }

    #[test]
    fn a_load_and_a_runs_scratch_are_named_by_literal() {
        let cut = Cut::parse("2026-10-31").unwrap();
        assert!(count_load(&bronze(), &cut, "j'1")
            .unwrap()
            .sql
            .ends_with("WHERE cut = DATE '2026-10-31' AND _load = 'j''1'"));
        assert_eq!(
            delete_scratch("r1").unwrap().sql,
            "DELETE FROM \"lake_maint\".\"quality_scratch\".\"record_icd\" WHERE job_id = 'r1'"
        );
        assert!(count_scratch("r1")
            .unwrap()
            .sql
            .starts_with("SELECT count(*) FROM"));
    }
}
