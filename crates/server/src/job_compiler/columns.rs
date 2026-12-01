//! Which listed source columns an extract reads (decision 0090, ruling
//! 68). Trino lowercases every name, so a mapping's `column` matches the
//! listing ignoring case, and the listed (Trino's) name is the one used.

use quality::mapping::{same_name, Mapping};

/// The listed columns the mapping reads, in the listing's order.
pub(super) fn mapped(mapping: &Mapping, listed: Vec<(String, String)>) -> Vec<(String, String)> {
    listed
        .into_iter()
        .filter(|(n, _)| {
            mapping
                .fields
                .values()
                .any(|f| same_name(&f.value.column, n))
        })
        .collect()
}

/// The record key's first column, if the source lists it as an integer
/// (text keys are never split, point 9).
pub(super) fn split_key<'a>(mapping: &Mapping, columns: &'a [(String, String)]) -> Option<&'a str> {
    let field = mapping.key.first()?;
    let column = &mapping.fields.get(field)?.value.column;
    let (name, ty) = columns.iter().find(|(n, _)| same_name(column, n))?;
    let ty = ty.to_ascii_lowercase();
    let integer = ["tinyint", "smallint", "integer", "bigint"].contains(&ty.as_str())
        || (ty.starts_with("decimal(") && ty.ends_with(",0)"));
    integer.then_some(name.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed() -> Vec<(String, String)> {
        [
            ("loanid", "bigint"),
            ("amount", "decimal(12,2)"),
            ("note", "varchar"),
        ]
        .iter()
        .map(|(n, t)| ((*n).to_string(), (*t).to_string()))
        .collect()
    }

    #[test]
    fn a_mixed_case_mapping_keeps_every_column_with_trinos_names() {
        let m = Mapping::parse(
            "dataset: loans\nsource: loans\nkey: [Id]\nfields:\n  \
             Id: { column: LoanId, type: number }\n  \
             Amount: { column: AMOUNT, type: number }\n",
        )
        .unwrap();
        let columns = mapped(&m, listed());
        assert_eq!(
            columns,
            [
                ("loanid".to_string(), "bigint".to_string()),
                ("amount".to_string(), "decimal(12,2)".to_string())
            ]
        );
        assert_eq!(split_key(&m, &columns), Some("loanid"));
    }
}
