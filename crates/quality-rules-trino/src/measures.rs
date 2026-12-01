//! `dimension_values`' rows for gold's insert (decision 0095): per field
//! and quality dimension, N, what the formula counts and its value, over
//! the cut's pinned silver. Written by an `INSERT … SELECT`, never read
//! back (decision 0090, ruling 40). Only counts and sums leave the data.
//!
//! Statements are bounded as `rule_results` and `field_quality` are: the
//! per-measure names are arrays zipped by `UNNEST`, the row measures go
//! [`MEASURES_PER_STATEMENT`] to a statement, the repeated keys (one
//! distinct count, a stage, each) [`REPEATS_PER_STATEMENT`], and each
//! reference summed for consistency is a statement of its own.

use quality_rules_compile::{Counted, Measure};
use quality_rules_sql::{expr_at, quote_ident, quote_text, Cut, Engine, Tables};
use quality_rules_tree::Expr;

use crate::{Error, Statement};

/// The row measures (completeness, validity, accuracy, timeliness) and the
/// same records' sums one statement counts at most.
pub const MEASURES_PER_STATEMENT: usize = 40;

/// The uniqueness measures one statement counts at most: each key's
/// distinct count is a stage of its own (`QUERY_HAS_TOO_MANY_STAGES`).
pub const REPEATS_PER_STATEMENT: usize = 4;

/// `dimension_values`' rows over `from` (a pinned relation) at `cut`, as
/// statements in gold's column order: `field`, `dimension`, `kind`, `n`,
/// `hits`, `hits_2`, `sum_a`, `sum_b`, `value`, `lower_better`. None when
/// the dataset declares no measures.
pub fn dimension_values(
    from: &str,
    measures: &[Measure],
    tables: &Tables,
    cut: &Cut,
) -> Result<Vec<Statement>, Error> {
    let w = Writer { from, tables, cut };
    let (mut rows, mut repeats, mut sums) = (Vec::new(), Vec::new(), Vec::new());
    let mut against: Vec<(&str, Vec<&Measure>)> = Vec::new();
    for m in measures {
        match &m.what {
            Counted::Rows { .. } => rows.push(m),
            Counted::Repeats { .. } => repeats.push(m),
            Counted::Sums { .. } => sums.push(m),
            Counted::SumAgainst { reference, .. } => {
                match against.iter_mut().find(|(r, _)| r == reference) {
                    Some((_, list)) => list.push(m),
                    None => against.push((reference, vec![m])),
                }
            }
        }
    }
    let mut out = Vec::new();
    for chunk in rows.chunks(MEASURES_PER_STATEMENT) {
        out.push(w.rows(chunk)?);
    }
    for chunk in repeats.chunks(REPEATS_PER_STATEMENT) {
        out.push(w.repeats(chunk)?);
    }
    for chunk in sums.chunks(MEASURES_PER_STATEMENT) {
        out.push(w.sums(chunk, None)?);
    }
    for (reference, list) in &against {
        out.push(w.sums(list, Some(reference))?);
    }
    Ok(out)
}

struct Writer<'a> {
    from: &'a str,
    tables: &'a Tables,
    cut: &'a Cut,
}

/// One array per output column, zipped by `UNNEST`.
#[derive(Default)]
struct Columns {
    field: Vec<String>,
    dimension: Vec<String>,
    kind: Vec<String>,
    n: Vec<String>,
    hits: Vec<String>,
    hits_2: Vec<String>,
    sum_a: Vec<String>,
    sum_b: Vec<String>,
    lower: Vec<String>,
}

const NULL_TEXT: &str = "CAST(NULL AS VARCHAR)";
const NULL_BIGINT: &str = "CAST(NULL AS BIGINT)";
const NULL_DOUBLE: &str = "CAST(NULL AS DOUBLE)";

/// The value from the zipped columns: completeness the share counted, the
/// others one less it; accuracy the mean of its two checks; consistency
/// one less the difference over set A's sum, never below 0. `NULL` when N
/// is 0 or set A sums to 0.
const VALUE: &str = "CASE WHEN u.n = 0 THEN NULL \
    WHEN u.sum_a IS NOT NULL THEN CASE WHEN u.sum_a = 0 THEN NULL \
    ELSE greatest(DOUBLE '0', 1 - abs(u.sum_a - u.sum_b) / abs(u.sum_a)) END \
    WHEN u.lower_better THEN CAST(u.hits AS DOUBLE) / u.n \
    WHEN u.hits_2 IS NOT NULL THEN ((1 - CAST(u.hits AS DOUBLE) / u.n) \
    + (1 - CAST(u.hits_2 AS DOUBLE) / u.n)) / 2 \
    ELSE 1 - CAST(u.hits AS DOUBLE) / u.n END";

impl Columns {
    fn names(&mut self, m: &Measure) -> Result<(), Error> {
        self.field.push(quote_text(&m.field)?);
        self.dimension.push(quote_text(m.dimension.name())?);
        self.kind.push(match m.kind {
            Some(k) => quote_text(k)?,
            None => NULL_TEXT.into(),
        });
        self.lower.push(m.lower_better().to_string());
        Ok(())
    }

    fn select(&self, counts: &str) -> Statement {
        let array = |c: &[String]| format!("ARRAY[{}]", c.join(", "));
        Statement {
            sql: format!(
                "SELECT u.field, u.dimension, u.kind, u.n, u.hits, u.hits_2, u.sum_a, u.sum_b, \
                 {VALUE}, u.lower_better FROM ({counts}) AS c CROSS JOIN UNNEST({}, {}, {}, {}, \
                 {}, {}, {}, {}, {}) AS u (field, dimension, kind, n, hits, hits_2, sum_a, \
                 sum_b, lower_better)",
                array(&self.field),
                array(&self.dimension),
                array(&self.kind),
                array(&self.n),
                array(&self.hits),
                array(&self.hits_2),
                array(&self.sum_a),
                array(&self.sum_b),
                array(&self.lower),
            ),
        }
    }
}

impl Writer<'_> {
    fn sql(&self, e: &Expr) -> Result<String, Error> {
        Ok(expr_at(e, Engine::Trino, self.tables, self.cut)?.text)
    }

    /// Two-valued: `NULL` read as `default`.
    fn truth(&self, e: &Expr, default: bool) -> Result<String, Error> {
        Ok(format!("coalesce({}, {default})", self.sql(e)?))
    }

    fn rows(&self, measures: &[&Measure]) -> Result<Statement, Error> {
        let mut cols = Columns::default();
        let (mut per_record, mut counts) = (Vec::new(), Vec::new());
        for (i, m) in measures.iter().enumerate() {
            let Counted::Rows { hits, hits_2 } = &m.what else {
                unreachable!("row measures only");
            };
            cols.names(m)?;
            per_record.push(format!("{} AS \"c{i}\"", self.truth(&m.counts, false)?));
            per_record.push(format!("{} AS \"h{i}\"", self.truth(hits, false)?));
            counts.push(format!("count(*) FILTER (WHERE \"c{i}\") AS n{i}"));
            counts.push(format!(
                "count(*) FILTER (WHERE \"c{i}\" AND \"h{i}\") AS x{i}"
            ));
            cols.n.push(format!("n{i}"));
            cols.hits.push(format!("x{i}"));
            match hits_2 {
                Some(h) => {
                    per_record.push(format!("{} AS \"k{i}\"", self.truth(h, false)?));
                    counts.push(format!(
                        "count(*) FILTER (WHERE \"c{i}\" AND \"k{i}\") AS y{i}"
                    ));
                    cols.hits_2.push(format!("y{i}"));
                }
                None => cols.hits_2.push(NULL_BIGINT.into()),
            }
            cols.sum_a.push(NULL_DOUBLE.into());
            cols.sum_b.push(NULL_DOUBLE.into());
        }
        Ok(cols.select(&format!(
            "SELECT {} FROM (SELECT {} FROM {}) r",
            counts.join(", "),
            per_record.join(", "),
            self.from
        )))
    }

    /// Each repetition of a non-empty key after its first: the records
    /// with a key less the distinct keys.
    fn repeats(&self, measures: &[&Measure]) -> Result<Statement, Error> {
        let mut cols = Columns::default();
        let (mut per_record, mut counts) = (Vec::new(), Vec::new());
        for (i, m) in measures.iter().enumerate() {
            let Counted::Repeats { key, empty } = &m.what else {
                unreachable!("repeats only");
            };
            cols.names(m)?;
            let key = match key.as_slice() {
                [one] => self.sql(one)?,
                many => {
                    let parts = many
                        .iter()
                        .map(|k| Ok(format!("CAST({} AS VARCHAR)", self.sql(k)?)))
                        .collect::<Result<Vec<_>, Error>>()?;
                    format!("ARRAY[{}]", parts.join(", "))
                }
            };
            per_record.push(format!("{} AS \"c{i}\"", self.truth(&m.counts, false)?));
            per_record.push(format!(
                "({} AND NOT {}) AS \"h{i}\"",
                self.truth(&m.counts, false)?,
                self.truth(empty, true)?
            ));
            per_record.push(format!("{key} AS \"v{i}\""));
            counts.push(format!("count(*) FILTER (WHERE \"c{i}\") AS n{i}"));
            counts.push(format!(
                "count(*) FILTER (WHERE \"h{i}\") \
                 - count(DISTINCT CASE WHEN \"h{i}\" THEN \"v{i}\" END) AS x{i}"
            ));
            cols.n.push(format!("n{i}"));
            cols.hits.push(format!("x{i}"));
            cols.hits_2.push(NULL_BIGINT.into());
            cols.sum_a.push(NULL_DOUBLE.into());
            cols.sum_b.push(NULL_DOUBLE.into());
        }
        Ok(cols.select(&format!(
            "SELECT {} FROM (SELECT {} FROM {}) r",
            counts.join(", "),
            per_record.join(", "),
            self.from
        )))
    }

    /// Set A's sum over the measure's records against set B's: over the
    /// same records, or `reference`'s column summed whole.
    fn sums(&self, measures: &[&Measure], reference: Option<&str>) -> Result<Statement, Error> {
        let mut cols = Columns::default();
        let (mut per_record, mut counts, mut other) = (Vec::new(), Vec::new(), Vec::new());
        for (i, m) in measures.iter().enumerate() {
            cols.names(m)?;
            let (a, b) = match &m.what {
                Counted::Sums { a, b } => (a, Some(b)),
                Counted::SumAgainst { a, column, .. } => {
                    other.push(format!(
                        "coalesce(sum(TRY_CAST({} AS DOUBLE)), DOUBLE '0') AS b{i}",
                        quote_ident(column)?
                    ));
                    (a, None)
                }
                _ => unreachable!("sums only"),
            };
            per_record.push(format!("{} AS \"c{i}\"", self.truth(&m.counts, false)?));
            per_record.push(format!("CAST({} AS DOUBLE) AS \"a{i}\"", self.sql(a)?));
            counts.push(format!("count(*) FILTER (WHERE \"c{i}\") AS n{i}"));
            counts.push(format!(
                "coalesce(sum(\"a{i}\") FILTER (WHERE \"c{i}\"), DOUBLE '0') AS a{i}"
            ));
            if let Some(b) = b {
                per_record.push(format!("CAST({} AS DOUBLE) AS \"b{i}\"", self.sql(b)?));
                counts.push(format!(
                    "coalesce(sum(\"b{i}\") FILTER (WHERE \"c{i}\"), DOUBLE '0') AS b{i}"
                ));
            }
            cols.n.push(format!("n{i}"));
            cols.hits.push(NULL_BIGINT.into());
            cols.hits_2.push(NULL_BIGINT.into());
            cols.sum_a.push(format!("a{i}"));
            cols.sum_b.push(format!("b{i}"));
        }
        let mut body = format!(
            "SELECT {} FROM (SELECT {} FROM {}) r",
            counts.join(", "),
            per_record.join(", "),
            self.from
        );
        if let Some(reference) = reference {
            body = format!(
                "SELECT * FROM ({body}) AS s CROSS JOIN (SELECT {} FROM {}) AS o",
                other.join(", "),
                self.reference(reference)?
            );
        }
        Ok(cols.select(&body))
    }

    /// The reference's pinned relation, or its table, with its condition.
    fn reference(&self, name: &str) -> Result<String, Error> {
        let unknown = || Error::Sql(quality_rules_sql::Error::UnknownReference(name.into()));
        let table = self.tables.get(name).ok_or_else(unknown)?;
        let relation = match &table.pinned {
            Some(p) => p.clone(),
            None => table
                .path
                .iter()
                .map(|p| quote_ident(p))
                .collect::<Result<Vec<_>, _>>()?
                .join("."),
        };
        Ok(match &table.filter {
            Some(f) => format!("{relation} WHERE {}", self.sql(f)?),
            None => relation,
        })
    }
}
