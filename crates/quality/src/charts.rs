//! The chart catalog (decision 0031): each chart with what it needs from a
//! dataset. The evaluation writes, per dataset and cut, which charts the
//! dataset meets (gold's `dataset_charts`) and the rows of those it draws
//! (gold's `chart_<id>`); BI draws them (decision 0103). The ICD's charts
//! (decision 0057) need an entity, and a segment; the update recency an
//! update date; the groups' a dimension; the outliers an outlier amount and
//! a dimension; the PSI a drift variable; the remediation queues (decision
//! 0059) a dimension; the quality dimensions (decision 0095) and the SFC
//! view, whose cells are the measures' (field, dimension) pairs (decision
//! 0104), declared measures; the checked e-mail domains (decision 0097) an
//! approved `domain_resolves` rule.

/// A chart of the catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chart {
    /// Its id: gold's `chart_<id>` and its row in `dataset_charts`.
    pub id: &'static str,
    /// The field roles it needs from a dataset ([`crate::mapping::FieldRole`]
    /// by name), `measures`, or a rule pattern (`domain_resolves`).
    pub needs: &'static [&'static str],
}

/// Every chart, in the order a dashboard shows them.
pub const CATALOG: &[Chart] = &[
    Chart {
        id: "trend_by_cut",
        needs: &[],
    },
    Chart {
        id: "failures_by_dimension",
        needs: &[],
    },
    Chart {
        id: "failures_by_field",
        needs: &[],
    },
    Chart {
        id: "lowest_icd",
        needs: &[],
    },
    Chart {
        id: "icd_distribution",
        needs: &["entity"],
    },
    Chart {
        id: "bands_by_segment",
        needs: &["entity", "segment"],
    },
    Chart {
        id: "band_transitions",
        needs: &["entity"],
    },
    Chart {
        id: "sfc_view",
        needs: &["measures"],
    },
    Chart {
        id: "groups_p_chart",
        needs: &["dimension"],
    },
    Chart {
        id: "largest_groups",
        needs: &["dimension"],
    },
    Chart {
        id: "groups_changed",
        needs: &["dimension"],
    },
    Chart {
        id: "outliers_by_group",
        needs: &["outlier_amount", "dimension"],
    },
    Chart {
        id: "psi_by_decile",
        needs: &["drift"],
    },
    Chart {
        id: "remediation_queues",
        needs: &["dimension"],
    },
    Chart {
        id: "update_recency",
        needs: &["updated"],
    },
    Chart {
        id: "profiling",
        needs: &[],
    },
    Chart {
        id: "conformity_by_rule",
        needs: &[],
    },
    Chart {
        id: "time_by_stage",
        needs: &[],
    },
    // The quality dimensions (decision 0095): they need a dataset that
    // declares measures.
    Chart {
        id: "dimensions_by_field",
        needs: &["measures"],
    },
    Chart {
        id: "dimensions_by_cut",
        needs: &["measures"],
    },
    // The checked e-mail domains (decision 0097): an approved rule of the
    // `domain_resolves` pattern.
    Chart {
        id: "email_domains",
        needs: &["domain_resolves"],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapping::FieldRole;

    #[test]
    fn every_chart_is_named_once_and_needs_roles_measures_or_a_pattern() {
        let roles = [
            FieldRole::Entity,
            FieldRole::Dimension,
            FieldRole::Segment,
            FieldRole::Updated,
            FieldRole::OutlierAmount,
            FieldRole::Drift,
        ]
        .map(FieldRole::name);
        let mut ids: Vec<_> = CATALOG.iter().map(|c| c.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), CATALOG.len());
        for c in CATALOG {
            assert!(
                c.needs
                    .iter()
                    .all(|n| ["measures", "domain_resolves"].contains(n) || roles.contains(n)),
                "{}",
                c.id
            );
        }
    }
}
