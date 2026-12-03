//! An evaluate's chart tables (decision 0090, point 3.3; decision 0089,
//! point 2.1): each chart's rows for the cut, written into gold before the
//! scratch rows are dropped and before the flip.

use quality_rules_trino as trino;
use quality_rules_trino::{Run, Summary};

use crate::evaluate::{detail, EvaluateInput};
use crate::steps::Steps;
use crate::CompileError;

/// The chart tables (decision 0090, point 3.3), over the run's gold rows
/// and earlier cuts' current runs: the last statements before the scratch
/// rows are dropped (the trend's IGCD without entities reads them, as the
/// flip's `now` summary does) and the flip.
pub(crate) fn charts(
    steps: &mut Steps,
    run: &Run<'_>,
    input: &EvaluateInput<'_>,
    now: &Summary<'_>,
) -> Result<(), CompileError> {
    let rows = |t: &str, body: trino::Statement| trino::insert(detail(t), run, &body);
    let measured = !input.measures.is_empty();
    let met = trino::dataset_charts(input.mapping, measured)?;
    steps.insert("dataset_charts".into(), rows("dataset_charts", met)?);
    for (t, body) in [
        ("chart_trend_by_cut", trino::trend_by_cut(run, now)?),
        (
            "chart_conformity_by_rule",
            trino::conformity_by_rule(run, input.rules)?,
        ),
        (
            "chart_failures_by_dimension",
            trino::failures_by_dimension(run)?,
        ),
        ("chart_failures_by_field", trino::failures_by_field(run)?),
        ("chart_lowest_icd", trino::lowest_icd(run)?),
    ] {
        steps.insert(t.into(), rows(t, body)?);
    }
    // The entity, recency, SFC, groups, distribution and queues charts
    // only where the dataset meets them (an entity key, a segment, an
    // updated field, an SFC cell, a dimension, an outlier amount, a drift
    // variable); profiling always.
    for (id, body) in [
        ("profiling", trino::profiling(run, now.silver)?),
        ("icd_distribution", trino::icd_distribution(run)?),
        ("bands_by_segment", trino::bands_by_segment(run)?),
        ("band_transitions", trino::band_transitions(run)?),
        ("update_recency", trino::update_recency(run)?),
        ("sfc_view", trino::sfc_view(run)?),
        ("groups_p_chart", trino::groups_p_chart(run)?),
        ("largest_groups", trino::largest_groups(run)?),
        ("groups_changed", trino::groups_changed(run)?),
        ("outliers_by_group", trino::outliers_by_group(run)?),
        ("psi_by_decile", trino::psi_by_decile(run)?),
        ("remediation_queues", trino::remediation_queues(run)?),
    ] {
        if trino::meets(input.mapping, measured, id) {
            let t = format!("chart_{id}");
            steps.insert(t.clone(), rows(&t, body)?);
        }
    }
    if measured {
        let by_field = trino::dimensions_by_field(run)?;
        let t = "chart_dimensions_by_field";
        steps.insert(t.into(), rows(t, by_field)?);
        let by_cut = trino::dimensions_by_cut(run)?;
        let t = "chart_dimensions_by_cut";
        steps.insert(t.into(), rows(t, by_cut)?);
    }
    Ok(())
}
