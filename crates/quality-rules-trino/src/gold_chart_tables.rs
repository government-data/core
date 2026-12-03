//! The chart tables of the SFC, the groups, the distribution and the
//! queues (decision 0090, point 3.3; decision 0031's catalog): their
//! PostgreSQL forms' columns, their shares `before`, `now` and `base` as
//! `<name>_share` (`now` is also a function's name). Listed in
//! [`crate::DETAILS`].

use crate::gold_tables::GoldTable;

const BIGINT: &str = "BIGINT";
const DOUBLE: &str = "DOUBLE";
const TEXT: &str = "VARCHAR";

/// `sfc_view` (decision 0104): each cell, a (field, dimension) pair the
/// measures declare, over the active records, and the dataset's indicator.
/// Installs made before it keep the columns of decision 0058's cells
/// (`cell`, `ok`, `total`, `p`, `closeness`, `sfc`), empty in new rows.
pub(crate) const SFC_VIEW: GoldTable = GoldTable {
    name: "chart_sfc_view",
    columns: &[
        ("field", TEXT),
        ("dimension", TEXT),
        ("kind", TEXT),
        ("n", BIGINT),
        ("correct", DOUBLE),
        ("value", DOUBLE),
        ("passes", "BOOLEAN"),
        ("missing", BIGINT),
        ("margin", BIGINT),
        ("distance", DOUBLE),
        ("cells", BIGINT),
        ("passing", BIGINT),
        ("indicator", DOUBLE),
        ("band", TEXT),
    ],
};

/// `groups_p_chart`: each group's share of serious failures against its
/// dimension's, and the Laney limits.
pub(crate) const GROUPS_P_CHART: GoldTable = GoldTable {
    name: "chart_groups_p_chart",
    columns: &[
        ("dimension", TEXT),
        ("grp", TEXT),
        ("records", BIGINT),
        ("serious", BIGINT),
        ("p", DOUBLE),
        ("p_bar", DOUBLE),
        ("lcl", DOUBLE),
        ("ucl", DOUBLE),
        ("signal", TEXT),
    ],
};

/// `largest_groups`: per dimension, its largest groups.
pub(crate) const LARGEST_GROUPS: GoldTable = GoldTable {
    name: "chart_largest_groups",
    columns: &[
        ("dimension", TEXT),
        ("grp", TEXT),
        ("records", BIGINT),
        ("serious", BIGINT),
        ("serious_share", DOUBLE),
        ("icd", DOUBLE),
    ],
};

/// `groups_changed`: per dimension, the groups whose share of serious
/// failures moved most since the previous cut.
pub(crate) const GROUPS_CHANGED: GoldTable = GoldTable {
    name: "chart_groups_changed",
    columns: &[
        ("dimension", TEXT),
        ("grp", TEXT),
        ("before_share", DOUBLE),
        ("now_share", DOUBLE),
        ("change", DOUBLE),
    ],
};

/// `outliers_by_group`: per variable and dimension, the groups with the
/// most outliers.
pub(crate) const OUTLIERS_BY_GROUP: GoldTable = GoldTable {
    name: "chart_outliers_by_group",
    columns: &[
        ("variable", TEXT),
        ("dimension", TEXT),
        ("grp", TEXT),
        ("records", BIGINT),
        ("low", BIGINT),
        ("high", BIGINT),
        ("share", DOUBLE),
    ],
};

/// `psi_by_decile`: per drift variable, each decile's share in the
/// previous cut and in this one, and the PSI.
pub(crate) const PSI_BY_DECILE: GoldTable = GoldTable {
    name: "chart_psi_by_decile",
    columns: &[
        ("variable", TEXT),
        ("decile", BIGINT),
        ("base_share", DOUBLE),
        ("now_share", DOUBLE),
        ("psi", DOUBLE),
    ],
};

/// `remediation_queues` (decision 0059): per dimension, its queues with
/// the most open findings. `slas_seq` is the gold run order of the write:
/// the evaluate's `run_seq`, or a later `slas` job's, which rewrites a
/// cut's current run with new SLAs; readers take the highest (decision
/// 0089, ruling of 2026-12-03).
pub(crate) const REMEDIATION_QUEUES: GoldTable = GoldTable {
    name: "chart_remediation_queues",
    columns: &[
        ("dimension", TEXT),
        ("grp", TEXT),
        ("open", BIGINT),
        ("overdue", BIGINT),
        ("resolved", BIGINT),
        ("oldest_days", BIGINT),
        ("sla_days", BIGINT),
        ("priority", DOUBLE),
        ("slas_seq", BIGINT),
    ],
};

/// `email_domains` (decision 0097): per e-mail field a `domain_resolves`
/// rule checks, each domain of the records the rule evaluates, its records
/// and its state (`resolves`, `does_not_resolve`, `unknown`, or
/// `no_domain` for a value without one) with the resolver's reason.
/// Domains with fewer than [`crate::EMAIL_DOMAINS_FEWEST`] records are one
/// row per field and state, `grouped`, without domain or reason; `domains`
/// counts the domains a row holds. Never an address.
pub(crate) const EMAIL_DOMAINS: GoldTable = GoldTable {
    name: "chart_email_domains",
    columns: &[
        ("field", TEXT),
        ("domain", TEXT),
        ("state", TEXT),
        ("reason", TEXT),
        ("records", BIGINT),
        ("domains", BIGINT),
        ("grouped", "BOOLEAN"),
    ],
};
