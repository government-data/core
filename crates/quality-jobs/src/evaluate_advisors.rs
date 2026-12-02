//! The advisors' chart rows of an evaluate (decision 0098, point 3): on a
//! client dataset whose mapping marks its `advisor` field, the score, what
//! to fix first and the timeline, over the run's findings and the previous
//! cut's; on the advisors' dataset, the offices. Nothing on any other.

use quality_rules_trino as trino;
use quality_rules_trino::{AdvisorFindings, Cut, Run};

use crate::evaluate::{detail, EvaluateInput};
use crate::steps::Steps;
use crate::CompileError;

/// After the findings and before the scratch rows go: the score and the
/// fields read them; the timeline reads the score just written.
pub(crate) fn advisors(
    steps: &mut Steps,
    run: &Run<'_>,
    input: &EvaluateInput<'_>,
    silver: &str,
    previous: Option<&Cut>,
) -> Result<(), CompileError> {
    let rows = |t: &str, body: trino::Statement| trino::insert(detail(t), run, &body);
    if let Some(offices) = trino::advisor_offices(silver, input.mapping)? {
        let t = "chart_advisor_offices";
        steps.insert(t.into(), rows(t, offices)?);
    }
    let before = previous
        .map(|p| trino::previous_findings(run.dataset, p))
        .transpose()?;
    let now = trino::run_findings(run)?;
    let findings = AdvisorFindings {
        current: now.relations(),
        previous: before.as_ref().map(trino::GoldFindings::relations),
    };
    let mapping = input.mapping;
    let score = trino::advisor_score(run, mapping, run.run_id, findings)?;
    let fields = trino::advisor_fields(run, mapping, run.run_id, input.rules, now.relations())?;
    let timeline = trino::advisor_timeline(run, mapping)?;
    for (t, body) in [
        ("chart_advisor_score", score),
        ("chart_advisor_fields", fields),
        ("chart_advisor_timeline", timeline),
    ] {
        if let Some(body) = body {
            steps.insert(t.into(), rows(t, body)?);
        }
    }
    Ok(())
}
