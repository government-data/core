//! Every dataset's global rules start alike (decision 0106): the same
//! sections in the same order, empty, each said what it holds, so every
//! dataset has one structure, whatever made it (a map's proposal, a lake
//! table started, a file opened that the dataset lacks).

/// `dataset`'s global rules as they start: lists, derived fields, the
/// quality dimensions' measures, references and named rules, all empty.
pub fn global_skeleton(dataset: &str) -> String {
    format!(
        "dataset: {dataset}\n\
         \n\
         # Lists of values the rules name (`in: {{ list: … }}`).\n\
         lists: {{}}\n\
         \n\
         # Fields computed from others against the cut: `Name: \"expression\"`.\n\
         derived: {{}}\n\
         \n\
         # The quality dimensions measured per field (decision 0095).\n\
         measures: {{}}\n\
         \n\
         # Other datasets the rules may read: `alias: {{ dataset: …, key: … }}`.\n\
         references: {{}}\n\
         \n\
         # Rules the files extend by name: `name: {{ check: …, … }}`.\n\
         named: {{}}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_with_every_section_empty() {
        let text = global_skeleton("loans");
        let file = quality_rules::parse(&text).unwrap();
        assert!(file.derived.is_empty());
        for section in ["lists:", "derived:", "measures:", "references:", "named:"] {
            assert!(text.contains(&format!("\n{section} {{}}\n")), "{section}");
        }
        assert!(text.starts_with("dataset: loans\n"));
    }
}
