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
//!
//! Each row also carries the same counts and value over the active records
//! only (`*_active`, decision 0104: the SFC indicator's cells): the
//! measure's population and the `active` role's records (decision 0058,
//! point 2); without an `active` field, the same as over every record.
//! Duplicates are then repetitions among the active records; a
//! consistency's set B from another source is still summed whole.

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
/// `hits`, `hits_2`, `sum_a`, `sum_b`, `value`, `lower_better`, then `n`,
/// `hits`, `hits_2`, `sum_a`, `sum_b` and `value` over the records
/// `active` (SQL over the record's fields; `None`, every record) as
/// `*_active`. None when the dataset declares no measures.
pub fn dimension_values(
    from: &str,
    measures: &[Measure],
    tables: &Tables,
    cut: &Cut,
    active: Option<&str>,
) -> Result<Vec<Statement>, Error> {
    let w = Writer {
        from,
        tables,
        cut,
        active,
    };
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
    // Over the active records each key is counted twice: half as many.
    let per = match active {
        Some(_) => REPEATS_PER_STATEMENT.div_ceil(2),
        None => REPEATS_PER_STATEMENT,
    };
    for chunk in repeats.chunks(per) {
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
    active: Option<&'a str>,
}

/// The counts of one measure, over every record or the active ones.
#[derive(Default)]
struct Counts {
    n: Vec<String>,
    hits: Vec<String>,
    hits_2: Vec<String>,
    sum_a: Vec<String>,
    sum_b: Vec<String>,
}

/// One array per output column, zipped by `UNNEST`.
#[derive(Default)]
struct Columns {
    field: Vec<String>,
    dimension: Vec<String>,
    kind: Vec<String>,
    all: Counts,
    act: Counts,
    lower: Vec<String>,
}

const NULL_TEXT: &str = "CAST(NULL AS VARCHAR)";
const NULL_BIGINT: &str = "CAST(NULL AS BIGINT)";
const NULL_DOUBLE: &str = "CAST(NULL AS DOUBLE)";

/// The value from the zipped columns: completeness the share counted, the
/// others one less it; accuracy the mean of its two checks; consistency
/// one less the difference over set A's sum, never below 0. `NULL` when N
/// is 0 or set A sums to 0.
fn value(s: &str) -> String {
    format!(
        "CASE WHEN u.n{s} = 0 THEN NULL \
         WHEN u.sum_a{s} IS NOT NULL THEN CASE WHEN u.sum_a{s} = 0 THEN NULL \
         ELSE greatest(DOUBLE '0', 1 - abs(u.sum_a{s} - u.sum_b{s}) / abs(u.sum_a{s})) END \
         WHEN u.lower_better THEN CAST(u.hits{s} AS DOUBLE) / u.n{s} \
         WHEN u.hits_2{s} IS NOT NULL THEN ((1 - CAST(u.hits{s} AS DOUBLE) / u.n{s}) \
         + (1 - CAST(u.hits_2{s} AS DOUBLE) / u.n{s})) / 2 \
         ELSE 1 - CAST(u.hits{s} AS DOUBLE) / u.n{s} END"
    )
}

/// A column's name over the active records.
const ACT: &str = "_active";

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
        let arrays = |c: &Counts| {
            [&c.n, &c.hits, &c.hits_2, &c.sum_a, &c.sum_b]
                .map(|a| array(a))
                .join(", ")
        };
        Statement {
            sql: format!(
                "SELECT u.field, u.dimension, u.kind, u.n, u.hits, u.hits_2, u.sum_a, u.sum_b, \
                 {}, u.lower_better, u.n{ACT}, u.hits{ACT}, u.hits_2{ACT}, u.sum_a{ACT}, \
                 u.sum_b{ACT}, {} FROM ({counts}) AS c CROSS JOIN UNNEST({}, {}, {}, {}, {}, \
                 {}) AS u (field, dimension, kind, n, hits, hits_2, sum_a, sum_b, n{ACT}, \
                 hits{ACT}, hits_2{ACT}, sum_a{ACT}, sum_b{ACT}, lower_better)",
                value(""),
                value(ACT),
                array(&self.field),
                array(&self.dimension),
                array(&self.kind),
                arrays(&self.all),
                arrays(&self.act),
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

    /// `agg` of the records where `cond` holds, as `name`, and over the
    /// active ones as `name` + `a`: the two columns' names, the same one
    /// without an `active` field.
    fn both(
        &self,
        counts: &mut Vec<String>,
        name: &str,
        cond: &str,
        agg: impl Fn(&str) -> String,
    ) -> (String, String) {
        counts.push(format!("{} AS {name}", agg(cond)));
        match self.active {
            Some(_) => {
                counts.push(format!(
                    "{} AS {name}a",
                    agg(&format!("{cond} AND \"__act\""))
                ));
                (name.to_string(), format!("{name}a"))
            }
            None => (name.to_string(), name.to_string()),
        }
    }

    /// The per-record columns' query: `per_record` and whether the record
    /// is active.
    fn records(&self, counts: &[String], mut per_record: Vec<String>) -> String {
        if let Some(a) = self.active {
            per_record.push(format!("coalesce({a}, false) AS \"__act\""));
        }
        format!(
            "SELECT {} FROM (SELECT {} FROM {}) r",
            counts.join(", "),
            per_record.join(", "),
            self.from
        )
    }

    fn rows(&self, measures: &[&Measure]) -> Result<Statement, Error> {
        let mut cols = Columns::default();
        let (mut per_record, mut counts) = (Vec::new(), Vec::new());
        let count = |c: &str| format!("count(*) FILTER (WHERE {c})");
        for (i, m) in measures.iter().enumerate() {
            let Counted::Rows { hits, hits_2 } = &m.what else {
                unreachable!("row measures only");
            };
            cols.names(m)?;
            per_record.push(format!("{} AS \"c{i}\"", self.truth(&m.counts, false)?));
            per_record.push(format!("{} AS \"h{i}\"", self.truth(hits, false)?));
            let c = format!("\"c{i}\"");
            let (n, na) = self.both(&mut counts, &format!("n{i}"), &c, count);
            let (x, xa) = self.both(
                &mut counts,
                &format!("x{i}"),
                &format!("{c} AND \"h{i}\""),
                count,
            );
            cols.all.n.push(n);
            cols.act.n.push(na);
            cols.all.hits.push(x);
            cols.act.hits.push(xa);
            match hits_2 {
                Some(h) => {
                    per_record.push(format!("{} AS \"k{i}\"", self.truth(h, false)?));
                    let (y, ya) = self.both(
                        &mut counts,
                        &format!("y{i}"),
                        &format!("{c} AND \"k{i}\""),
                        count,
                    );
                    cols.all.hits_2.push(y);
                    cols.act.hits_2.push(ya);
                }
                None => {
                    cols.all.hits_2.push(NULL_BIGINT.into());
                    cols.act.hits_2.push(NULL_BIGINT.into());
                }
            }
            for c in [&mut cols.all, &mut cols.act] {
                c.sum_a.push(NULL_DOUBLE.into());
                c.sum_b.push(NULL_DOUBLE.into());
            }
        }
        Ok(cols.select(&self.records(&counts, per_record)))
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
            let (n, na) = self.both(&mut counts, &format!("n{i}"), &format!("\"c{i}\""), |c| {
                format!("count(*) FILTER (WHERE {c})")
            });
            let (x, xa) = self.both(&mut counts, &format!("x{i}"), &format!("\"h{i}\""), |c| {
                format!(
                    "count(*) FILTER (WHERE {c}) \
                     - count(DISTINCT CASE WHEN {c} THEN \"v{i}\" END)"
                )
            });
            cols.all.n.push(n);
            cols.act.n.push(na);
            cols.all.hits.push(x);
            cols.act.hits.push(xa);
            for c in [&mut cols.all, &mut cols.act] {
                c.hits_2.push(NULL_BIGINT.into());
                c.sum_a.push(NULL_DOUBLE.into());
                c.sum_b.push(NULL_DOUBLE.into());
            }
        }
        Ok(cols.select(&self.records(&counts, per_record)))
    }

    /// Set A's sum over the measure's records against set B's: over the
    /// same records, or `reference`'s column summed whole (also against
    /// the active records' set A).
    fn sums(&self, measures: &[&Measure], reference: Option<&str>) -> Result<Statement, Error> {
        let mut cols = Columns::default();
        let (mut per_record, mut counts, mut other) = (Vec::new(), Vec::new(), Vec::new());
        let sum =
            |v: String| move |c: &str| format!("coalesce(sum({v}) FILTER (WHERE {c}), DOUBLE '0')");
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
            let c = format!("\"c{i}\"");
            per_record.push(format!("{} AS {c}", self.truth(&m.counts, false)?));
            per_record.push(format!("CAST({} AS DOUBLE) AS \"a{i}\"", self.sql(a)?));
            let (n, na) = self.both(&mut counts, &format!("n{i}"), &c, |c| {
                format!("count(*) FILTER (WHERE {c})")
            });
            let (sa, saa) = self.both(&mut counts, &format!("a{i}"), &c, sum(format!("\"a{i}\"")));
            let (sb, sba) = match b {
                Some(b) => {
                    per_record.push(format!("CAST({} AS DOUBLE) AS \"b{i}\"", self.sql(b)?));
                    self.both(&mut counts, &format!("b{i}"), &c, sum(format!("\"b{i}\"")))
                }
                None => (format!("b{i}"), format!("b{i}")),
            };
            cols.all.n.push(n);
            cols.act.n.push(na);
            cols.all.sum_a.push(sa);
            cols.act.sum_a.push(saa);
            cols.all.sum_b.push(sb);
            cols.act.sum_b.push(sba);
            for c in [&mut cols.all, &mut cols.act] {
                c.hits.push(NULL_BIGINT.into());
                c.hits_2.push(NULL_BIGINT.into());
            }
        }
        let mut body = self.records(&counts, per_record);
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
