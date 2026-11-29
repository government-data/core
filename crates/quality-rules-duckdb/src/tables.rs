//! A listing of the lake (decision 0043): its namespaces as schemas, each
//! table with its columns (name and declared type, in order); an Iceberg
//! table's columns show only once it is described
//! (`tools/verify/lake_listing.py`). The catalog only, never a row.

use quality::source_tables::{SourceColumn, SourceTable};

use crate::{quoted, Error, Runner};

impl Runner {
    /// The attached lake's tables, at most `max`, and whether there were
    /// more: its namespaces as schemas, each table described for its
    /// columns.
    pub fn list_lake(&self, max: usize) -> Result<(Vec<SourceTable>, bool), Error> {
        let sql = format!(
            "SELECT schema_name, table_name FROM duckdb_tables() \
             WHERE database_name = 'lake' ORDER BY schema_name, table_name LIMIT {}",
            max + 1
        );
        let mut stmt = self.con.prepare(&sql)?;
        let mut tables: Vec<SourceTable> = stmt
            .query_map([], |r| {
                Ok(SourceTable {
                    schema: r.get(0)?,
                    name: r.get(1)?,
                    columns: Vec::new(),
                })
            })?
            .collect::<Result<_, _>>()?;
        let truncated = tables.len() > max;
        tables.truncate(max);
        for t in &mut tables {
            let sql = format!("DESCRIBE lake.{}.{}", quoted(&t.schema)?, quoted(&t.name)?);
            let mut stmt = self.con.prepare(&sql)?;
            t.columns = stmt
                .query_map([], |r| {
                    Ok(SourceColumn {
                        name: r.get(0)?,
                        data_type: r.get(1)?,
                        nullable: None,
                    })
                })?
                .collect::<Result<_, _>>()?;
        }
        Ok((tables, truncated))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lake_is_listed_by_namespace_each_table_with_its_columns() {
        let runner = Runner::new().unwrap();
        runner
            .con
            .execute_batch(
                "ATTACH ':memory:' AS lake;
                 CREATE SCHEMA lake.loans_bronze;
                 CREATE TABLE lake.loans_bronze.loans (\"Id\" VARCHAR, amount DOUBLE, cut DATE);
                 CREATE TABLE lake.loans_bronze.\"odd name\" (x INTEGER);",
            )
            .unwrap();
        let (tables, truncated) = runner.list_lake(10).unwrap();
        let named: Vec<_> = tables
            .iter()
            .map(|t| {
                let columns: Vec<_> = t.columns.iter().map(|c| c.name.as_str()).collect();
                (t.schema.as_str(), t.name.as_str(), columns.join(", "))
            })
            .collect();
        assert_eq!(
            named,
            [
                ("loans_bronze", "loans", "Id, amount, cut".into()),
                ("loans_bronze", "odd name", "x".into())
            ]
        );
        assert!(!truncated);
        assert!(runner.list_lake(1).unwrap().1, "cut at its most");
    }
}
