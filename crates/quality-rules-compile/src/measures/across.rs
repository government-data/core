//! The measures that read more than one field or record: accuracy (income
//! against expenses), consistency (two sums) and timeliness (an update
//! date against the days a risk profile allows).

use super::{call, number, rule, scope, zero, Compiler, Counted, GRACE_DAYS};
use crate::patterns::binary;
use crate::{or, FieldType, ProblemKind};
use quality_rules_model::{
    Accuracy, At, Consistency, Dimension, Rule, SetB, Timeliness, DEFAULT_DAYS,
};
use quality_rules_tree::{BinaryOp, Expr, Function, Literal};

impl Compiler<'_, '_> {
    /// `e` summed as the guide sums: each empty number read as zero, and
    /// the whole as zero where it gives none.
    fn summed(&self, e: &Expr) -> Expr {
        let numbers = &self.schema.fields;
        let each = crate::text::rewrite(e.clone(), &mut |n| match n {
            Expr::Field(name) if numbers.get(&name) == Some(&FieldType::Number) => {
                zero(&Expr::Field(name))
            }
            other => other,
        });
        zero(&each)
    }

    /// A field of a number, or a finding.
    fn number(&mut self, rule: &Rule, name: &At<String>) -> Option<Expr> {
        let (f, t) = self.field(rule, &name.value, name.at)?;
        if t != FieldType::Number {
            self.bad(rule, name.at, "field", &name.value);
            return None;
        }
        Some(f)
    }

    /// Two measures, income's and expenses': each its own zeros, and the
    /// records with income below expenses, shared.
    pub(super) fn accuracy(&mut self, pair: &At<Accuracy>, seen: &mut Vec<String>) {
        let p = &pair.value;
        let s = scope(&p.population, &p.when);
        let income_rule = rule(Dimension::Accuracy, &p.income.value, p.income.at, &s);
        let expenses_rule = rule(Dimension::Accuracy, &p.expenses.value, p.expenses.at, &s);
        let mut twice = false;
        for (r, name) in [(&income_rule, &p.income), (&expenses_rule, &p.expenses)] {
            if seen.contains(&name.value) {
                let kind = ProblemKind::MeasuredTwice(name.value.clone());
                self.ctx.report(&r.id.value, name.at, kind);
                twice = true;
            }
            seen.push(name.value.clone());
        }
        let income = self.number(&income_rule, &p.income);
        let expenses = self.number(&expenses_rule, &p.expenses);
        let (Some(income), Some(expenses), false) = (income, expenses, twice) else {
            return;
        };
        let (income, expenses) = (self.summed(&income), self.summed(&expenses));
        let below = binary(BinaryOp::Lt, income.clone(), expenses.clone());
        for (r, f, name, kind) in [
            (&income_rule, &income, &p.income.value, "income"),
            (&expenses_rule, &expenses, &p.expenses.value, "expenses"),
        ] {
            let what = Counted::Rows {
                hits: binary(BinaryOp::Eq, f.clone(), number(0)),
                hits_2: Some(below.clone()),
            };
            self.push_kind(r, name, Dimension::Accuracy, Some(kind), what);
        }
    }

    /// The field's sum against set B: an expression over the same records,
    /// or a reference's column summed whole.
    pub(super) fn consistency(&mut self, field: &str, c: &At<Consistency>) {
        let s = scope(&c.value.population, &c.value.when);
        let r = rule(Dimension::Consistency, field, c.at, &s);
        let name = At {
            value: field.to_string(),
            at: c.at,
        };
        let Some(a) = self.number(&r, &name) else {
            return;
        };
        let b = &c.value.b;
        let what = match &b.value {
            SetB::Expression(text) => {
                let at = At {
                    value: text.clone(),
                    at: b.at,
                };
                let unit = crate::expand::Unit::plain(&r.id.value);
                let Some(e) = self.ctx.expr(&r, &unit, &at) else {
                    return;
                };
                Counted::Sums {
                    a: self.summed(&a),
                    b: self.summed(&e),
                }
            }
            SetB::Reference { reference } => {
                let declared = reference
                    .split_once('.')
                    .filter(|(name, column)| {
                        !column.is_empty() && self.ctx.file.references.contains_key(*name)
                    })
                    .map(|(name, column)| (name.to_string(), column.to_string()));
                let Some((reference, column)) = declared else {
                    let kind = ProblemKind::UnknownReference(reference.clone());
                    return self.ctx.report(&r.id.value, b.at, kind);
                };
                Counted::SumAgainst {
                    a: self.summed(&a),
                    reference,
                    column,
                }
            }
        };
        self.push(&r, field, Dimension::Consistency, what);
    }

    /// Each field late where its update date is missing or older than the
    /// days its record's profile allows, plus the grace.
    pub(super) fn timeliness(&mut self, t: &Timeliness) {
        let s = scope(&t.population, &t.when);
        let default = t.default_days.as_ref().map_or(DEFAULT_DAYS, |d| d.value);
        for name in &t.fields {
            let r = rule(Dimension::Timeliness, &name.value, name.at, &s);
            if self.field(&r, &name.value, name.at).is_none() {
                continue;
            }
            let Some(date) = self.update_date(&r, t, name) else {
                continue;
            };
            let Some(allowed) = self.allowed(&r, t, name, default) else {
                continue;
            };
            let days = call(Function::DaysSince, vec![date.clone()]);
            let limit = binary(BinaryOp::Add, allowed, number(GRACE_DAYS));
            let missing = Expr::IsNull {
                expr: Box::new(date),
                negated: false,
            };
            let what = Counted::Rows {
                hits: or(missing, binary(BinaryOp::Gt, days, limit)),
                hits_2: None,
            };
            self.push(&r, &name.value, Dimension::Timeliness, what);
        }
    }

    /// The field's own update date, else the general one, else the
    /// mapping's `updated` field: a date.
    fn update_date(&mut self, r: &Rule, t: &Timeliness, name: &At<String>) -> Option<Expr> {
        let date = t
            .dates
            .get(&name.value)
            .or(t.date.as_ref())
            .cloned()
            .or_else(|| {
                self.schema
                    .updated
                    .clone()
                    .map(|value| At { value, at: name.at })
            });
        let Some(date) = date else {
            self.ctx
                .report(&r.id.value, name.at, ProblemKind::Missing("date"));
            return None;
        };
        let (d, ty) = self.field(r, &date.value, date.at)?;
        if ty != FieldType::Date {
            self.bad(r, date.at, "date", &date.value);
            return None;
        }
        Some(d)
    }

    /// The days the record's profile allows: by `days`, else the default.
    fn allowed(
        &mut self,
        r: &Rule,
        t: &Timeliness,
        name: &At<String>,
        default: u32,
    ) -> Option<Expr> {
        let Some(profile) = &t.profile else {
            if !t.days.is_empty() {
                self.ctx
                    .report(&r.id.value, name.at, ProblemKind::Missing("profile"));
                return None;
            }
            return Some(number(default));
        };
        let (p, _) = self.field(r, &profile.value, profile.at)?;
        if t.days.is_empty() {
            return Some(number(default));
        }
        let key = call(Function::Upper, vec![call(Function::Trim, vec![p])]);
        let branches = t
            .days
            .iter()
            .map(|(name, days)| {
                let name = Expr::Literal(Literal::Text(name.trim().to_uppercase()));
                (name, number(days.value))
            })
            .collect();
        Some(Expr::Case {
            operand: Some(Box::new(key)),
            branches,
            otherwise: Some(Box::new(number(default))),
        })
    }
}
