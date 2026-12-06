//! The policies the core ships: an administrator attaches them to groups
//! without writing statements. They cannot be changed or removed, and their
//! names are reserved. A module ships its own (its manifest's
//! `permissions.policies`, quality-sdk decision 0009): data quality's left
//! with it (decision 0107). RustFS has policies of the same names for the
//! storage side (ADR 0016).

use crate::catalog::VIEW_AUDIT;
use crate::policy::{Policy, Statement};

/// Everything, on every resource: the administrators' own.
pub const ADMINISTRATOR: &str = "administrator";

/// The names, in display order.
pub const NAMES: [&str; 2] = [ADMINISTRATOR, "auditor"];

/// The managed policy named `name`.
pub fn find(name: &str) -> Option<Policy> {
    let (description, actions): (&str, Vec<&str>) = match name {
        ADMINISTRATOR => ("Everything, on every resource.", vec!["*"]),
        "auditor" => ("Internal control: the audit log.", vec![VIEW_AUDIT]),
        _ => return None,
    };
    Some(Policy {
        name: name.to_string(),
        description: description.to_string(),
        statements: vec![Statement::allow(&actions, &["*"])],
        managed: true,
    })
}

/// Every managed policy, in display order.
pub fn all() -> Vec<Policy> {
    NAMES.iter().filter_map(|n| find(n)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Permissions;

    fn grants(policy: &str, action: &str) -> bool {
        Permissions::from_policies(&[find(policy).unwrap()]).can(action, "*")
    }

    #[test]
    fn what_each_one_grants() {
        assert_eq!(all().len(), NAMES.len());
        assert!(grants(ADMINISTRATOR, "admin:ManagePolicies"));
        assert!(grants(ADMINISTRATOR, crate::catalog::MANAGE_MACHINES));
        // A module's actions too: `*` is every action.
        assert!(grants(ADMINISTRATOR, "quality:EditRules"));
        assert!(grants("auditor", VIEW_AUDIT));
        assert!(!grants("auditor", crate::catalog::MANAGE_MACHINES));
        assert!(!grants("auditor", "quality:ViewResults"));
    }
}
