//! An `install` job's bundle (decision 0090, step 14; the ruling of
//! 2026-12-01 on gap B): gold's schemas, tables and views, the scratch and
//! counts tables and the findings key's table, each of which can run
//! twice, then the findings key's one row, written only while there is
//! none. It runs as `qd-admin`, whose token the core gives only to a run
//! of this pinned bundle; the key comes from the run's secrets channel
//! into the `{{findings_key}}` placeholder, never in the bundle.

use quality::bundle::{Bundle, PlaceholderType};
use quality_rules_trino as trino;

use crate::steps::Steps;
use crate::{CompileError, Job};

/// The placeholder the findings key fills.
pub const FINDINGS_KEY: &str = "findings_key";

/// The install's bundle: `install_1`…`install_<n>`, then `findings_key`.
pub fn install(job: &Job<'_>) -> Result<Bundle, CompileError> {
    let mut steps = Steps::default();
    for (i, s) in trino::install().into_iter().enumerate() {
        steps.done(format!("install_{}", i + 1), s);
    }
    steps.text_placeholder(FINDINGS_KEY, PlaceholderType::Key);
    steps.insert(
        FINDINGS_KEY.into(),
        trino::findings_key_insert(FINDINGS_KEY)?,
    );
    Ok(job.bundle(steps))
}

/// The compiler and a digest of gold's install statements: what gold is
/// installed for, so a table or view added to gold (decision 0095's
/// `dimension_values`) installs again without a new version.
pub fn gold_layout() -> String {
    // FNV-1a, 64 bits: stable across builds and platforms.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for s in trino::install() {
        for b in s.sql.bytes().chain(b"\n".iter().copied()) {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{} gold-{hash:016x}", crate::COMPILER_VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;
    use quality::bundle::{fill, Expect, RunAs};

    #[test]
    fn the_gold_layout_names_the_compiler_and_the_install() {
        let layout = gold_layout();
        assert!(layout.starts_with(crate::COMPILER_VERSION));
        assert_eq!(layout, gold_layout(), "stable");
        assert_eq!(
            layout.len(),
            crate::COMPILER_VERSION.len() + " gold-".len() + 16
        );
    }

    fn job(kind: &str) -> Job<'_> {
        Job {
            run: "0b9c6a1e-0000-4000-8000-000000000061",
            kind,
            dataset: None,
            cut: None,
            attempt: 1,
            run_seq: None,
            catalog_commit: None,
        }
    }

    #[test]
    fn gold_is_made_then_the_key_written_from_its_placeholder() {
        let b = install(&job("install")).unwrap();
        assert!(b.well_formed());
        let n = b.statements.len();
        assert_eq!(n, trino::install().len() + 1);
        assert!(b.statements[..n - 1]
            .iter()
            .all(|s| s.expects == Expect::Done && s.run_as == RunAs::Job));
        let key = &b.statements[n - 1];
        assert_eq!(key.id, FINDINGS_KEY);
        assert!(matches!(key.expects, Expect::Count { .. }));
        assert_eq!(b.placeholders[0].ty, PlaceholderType::Key);
        let hex = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
        let filled = fill(&key.sql, &[(&b.placeholders[0], hex)]).unwrap();
        assert!(filled.contains(&format!("SELECT X'{hex}' WHERE NOT EXISTS")));
        assert!(fill(&key.sql, &[(&b.placeholders[0], "zz")]).is_none());
        assert!(
            !install(&job("evaluate")).unwrap().well_formed(),
            "install only"
        );
    }
}
