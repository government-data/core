//! The measures of the quality dimensions (decision 0095) as trees: per
//! field, the records a dimension's formula counts (N) and what it counts
//! in them. Every count is over all the records of the measure's scope,
//! empty values included; a hit is two-valued, never `NULL`.

mod across;

use crate::context::Context;
use crate::expand::Unit;
use crate::field::literal;
use crate::patterns::{applies, is_empty, not};
use crate::{or, FieldType, Problem, ProblemKind, Schema};
use quality_rules_model::{
    At, Dimension, FieldList, Measures, Position, Rule, RulesFile, Scope, Text, ValidityKind,
};
use quality_rules_tree::{Expr, Function, Literal};

/// One measure of one field, ready for an engine.
#[derive(Debug, Clone, PartialEq)]
pub struct Measure {
    pub field: String,
    pub dimension: Dimension,
    /// Validity's kind; accuracy's `income` or `expenses`.
    pub kind: Option<&'static str>,
    /// The records counted in N: the measure's population and condition.
    pub counts: Expr,
    pub what: Counted,
}

impl Measure {
    /// Completeness counts what is missing: for it the lower, the better.
    pub fn lower_better(&self) -> bool {
        self.dimension == Dimension::Completeness
    }
}

/// What a measure counts among N.
#[derive(Debug, Clone, PartialEq)]
pub enum Counted {
    /// Records where `hits` holds (empty, invalid, zero, late) and, for
    /// accuracy, where `hits_2` holds (income below expenses).
    Rows { hits: Expr, hits_2: Option<Expr> },
    /// Each repetition of a key after its first; an empty key is none.
    Repeats { key: Vec<Expr>, empty: Expr },
    /// The field's sum (A) and an expression's over the same records (B).
    Sums { a: Expr, b: Expr },
    /// The field's sum (A) and a reference's column summed whole (B).
    SumAgainst {
        a: Expr,
        reference: String,
        column: String,
    },
}

/// The allowed days' grace before a record is late (the guide's formula).
pub const GRACE_DAYS: u32 = 30;

/// Every measure of `file` it can compile, and the problems of the others.
pub fn compile_measures(file: &RulesFile, schema: &Schema) -> (Vec<Measure>, Vec<Problem>) {
    let mut ctx = Context::new(file, schema);
    let mut out = Vec::new();
    if let Some(m) = &file.measures {
        let mut c = Compiler {
            ctx: &mut ctx,
            schema,
            out: &mut out,
        };
        c.all(&m.value);
    }
    (out, ctx.problems)
}

struct Compiler<'c, 'a> {
    ctx: &'c mut Context<'a>,
    schema: &'c Schema,
    out: &'c mut Vec<Measure>,
}

/// A measure's scope from its own `population` and `when`.
fn scope(population: &Option<At<String>>, when: &Option<At<String>>) -> Scope {
    Scope {
        population: population.clone(),
        when: when.clone(),
    }
}

/// A measure's place, as a rule `id` lint and compiling report under.
fn rule(dimension: Dimension, field: &str, at: Position, scope: &Scope) -> Rule {
    Rule {
        id: At {
            value: format!("measures.{}.{field}", dimension.name()),
            at,
        },
        population: scope.population.clone(),
        when: scope.when.clone(),
        ..Rule::default()
    }
}

fn number(n: u32) -> Expr {
    Expr::Literal(Literal::Number(n.to_string()))
}

fn call(function: Function, args: Vec<Expr>) -> Expr {
    Expr::Call { function, args }
}

fn regex(e: Expr, pattern: &str) -> Expr {
    call(
        Function::RegexpLike,
        vec![e, Expr::Literal(Literal::Text(pattern.into()))],
    )
}

fn zero(e: &Expr) -> Expr {
    call(Function::Coalesce, vec![e.clone(), number(0)])
}

impl Compiler<'_, '_> {
    fn all(&mut self, m: &Measures) {
        if let Some(list) = &m.completeness {
            self.completeness(&list.value);
        }
        for (field, v) in &m.validity {
            let rule = rule(Dimension::Validity, field, v.at, &v.value.scope);
            self.validity(&rule, field, v);
        }
        for (field, u) in &m.uniqueness {
            let s = scope(&u.value.population, &u.value.when);
            let rule = rule(Dimension::Uniqueness, field, u.at, &s);
            self.uniqueness(&rule, field, &u.value);
        }
        let mut seen = Vec::new();
        for pair in &m.accuracy {
            self.accuracy(pair, &mut seen);
        }
        for (field, c) in &m.consistency {
            self.consistency(field, c);
        }
        if let Some(t) = &m.timeliness {
            self.timeliness(&t.value);
        }
    }

    fn push(&mut self, rule: &Rule, field: &str, dimension: Dimension, what: Counted) {
        self.push_kind(rule, field, dimension, None, what);
    }

    fn push_kind(
        &mut self,
        rule: &Rule,
        field: &str,
        dimension: Dimension,
        kind: Option<&'static str>,
        what: Counted,
    ) {
        let Some(counts) = applies(self.ctx, rule, &Unit::plain(&rule.id.value)) else {
            return;
        };
        self.out.push(Measure {
            field: field.to_string(),
            dimension,
            kind,
            counts,
            what,
        });
    }

    fn field(&mut self, rule: &Rule, name: &str, at: Position) -> Option<(Expr, FieldType)> {
        self.ctx.field(rule, name, at)
    }

    fn bad(&mut self, rule: &Rule, at: Position, parameter: &'static str, value: &str) {
        let kind = ProblemKind::BadValue {
            parameter,
            value: value.to_string(),
        };
        self.ctx.report(&rule.id.value, at, kind);
    }

    fn completeness(&mut self, list: &FieldList) {
        let mut seen: Vec<&str> = Vec::new();
        let none = Scope::default();
        for (field, at, scope) in list.entries() {
            let rule = rule(Dimension::Completeness, field, at, scope.unwrap_or(&none));
            if seen.contains(&field) {
                let kind = ProblemKind::MeasuredTwice(field.to_string());
                self.ctx.report(&rule.id.value, at, kind);
                continue;
            }
            seen.push(field);
            let Some((f, _)) = self.field(&rule, field, at) else {
                continue;
            };
            let what = Counted::Rows {
                hits: is_empty(f),
                hits_2: None,
            };
            self.push(&rule, field, Dimension::Completeness, what);
        }
    }

    fn validity(&mut self, rule: &Rule, field: &str, v: &At<quality_rules_model::Validity>) {
        let Some((f, t)) = self.field(rule, field, v.at) else {
            return;
        };
        let kind = v.value.kind;
        let empty = is_empty(f.clone());
        let trimmed = call(Function::Trim, vec![f.clone()]);
        let hits = match kind {
            // Any space, the no-break space included, anywhere.
            ValidityKind::Document => or(empty, regex(f, "[\\s\\S]*[\\s\u{a0}][\\s\\S]*")),
            // A character other than a letter, a space, `'`, `-` or `.`.
            ValidityKind::Name => or(
                empty,
                regex(f, "[\\s\\S]*[^\\p{L}\\p{M}\\s\u{a0}'.\\-][\\s\\S]*"),
            ),
            ValidityKind::Phone => or(empty, not(regex(trimmed, "[0-9]{10}"))),
            ValidityKind::Email => or(empty, not(regex(trimmed, "[^@\\s]+@[^@\\s]+\\.[^@\\s]+"))),
            ValidityKind::Date => {
                if t != FieldType::Date {
                    return self.bad(rule, v.at, "kind", kind.name());
                }
                let Some((low, high)) = self.date_range(rule, v) else {
                    return;
                };
                let within = Expr::Between {
                    expr: Box::new(f.clone()),
                    low: Box::new(low),
                    high: Box::new(high),
                    negated: false,
                };
                let missing = Expr::IsNull {
                    expr: Box::new(f),
                    negated: false,
                };
                or(missing, not(within))
            }
            ValidityKind::Financial => {
                let number = match t {
                    FieldType::Number => f,
                    FieldType::Text | FieldType::Email => Expr::Cast {
                        expr: Box::new(trimmed),
                        to: quality_rules_tree::Type::Decimal,
                    },
                    _ => return self.bad(rule, v.at, "kind", kind.name()),
                };
                Expr::IsNull {
                    expr: Box::new(number),
                    negated: false,
                }
            }
        };
        if kind != ValidityKind::Date && (v.value.min.is_some() || v.value.max.is_some()) {
            let at = v
                .value
                .min
                .as_ref()
                .or(v.value.max.as_ref())
                .map_or(v.at, |m| m.at);
            self.ctx
                .report(&rule.id.value, at, ProblemKind::NotApplicable("min"));
            return;
        }
        let what = Counted::Rows { hits, hits_2: None };
        self.push_kind(rule, field, Dimension::Validity, Some(kind.name()), what);
    }

    /// A date's first and last valid dates: `min` is needed, `max` is the
    /// cut unless given; each a date or `:cut`.
    fn date_range(
        &mut self,
        rule: &Rule,
        v: &At<quality_rules_model::Validity>,
    ) -> Option<(Expr, Expr)> {
        let Some(min) = &v.value.min else {
            self.ctx
                .report(&rule.id.value, v.at, ProblemKind::Missing("min"));
            return None;
        };
        let mut bound = |b: &At<Text>, parameter| {
            if b.value.0.trim() == ":cut" {
                return Some(Expr::Cut);
            }
            literal(self.ctx, rule, FieldType::Date, &b.value, parameter, b.at)
        };
        let low = bound(min, "min");
        let high = match &v.value.max {
            Some(max) => bound(max, "max"),
            None => Some(Expr::Cut),
        };
        Some((low?, high?))
    }

    fn uniqueness(&mut self, rule: &Rule, field: &str, u: &quality_rules_model::Uniqueness) {
        let at = rule.id.at;
        let names: Vec<String> = match &u.key {
            Some(k) => k.value.names().into_iter().map(String::from).collect(),
            None => vec![field.to_string()],
        };
        let key_at = u.key.as_ref().map_or(at, |k| k.at);
        if u.key.is_some() && self.field(rule, field, at).is_none() {
            return;
        }
        let normalize = u.normalize.as_ref().is_some_and(|n| n.value);
        let mut key = Vec::new();
        let mut empties = Vec::new();
        for name in &names {
            let Some((f, t)) = self.field(rule, name, key_at) else {
                return;
            };
            empties.push(is_empty(f.clone()));
            key.push(match (normalize, t) {
                (true, _) => Expr::Normalized(Box::new(f)),
                (false, FieldType::Text | FieldType::Email) => {
                    call(Function::Upper, vec![call(Function::Trim, vec![f])])
                }
                (false, _) => f,
            });
        }
        let Some(empty) = empties.into_iter().reduce(or) else {
            return;
        };
        let what = Counted::Repeats { key, empty };
        self.push(rule, field, Dimension::Uniqueness, what);
    }
}
