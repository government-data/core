//! The actions the core knows, and the kind of resource each one acts on.
//! A module declares its own, with their kinds (quality-sdk decision 0009;
//! data quality's left with it, decision 0107).

/// The kinds of resource of the core's own actions, as the first part of a
/// resource name: none, they all act on the installation as a whole.
pub const RESOURCE_KINDS: [&str; 0] = [];

/// An action of the catalog: `service:Verb`, and the kind of resource it acts
/// on (`None`: it acts on the installation as a whole, whose resource is `*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Action {
    pub name: &'static str,
    pub resource: Option<&'static str>,
}

const fn global(name: &'static str) -> Action {
    Action {
        name,
        resource: None,
    }
}

/// Every action, in display order.
pub const ACTIONS: [Action; 7] = [
    global("admin:Configure"),
    global("admin:ManageUsers"),
    global("admin:ManagePolicies"),
    global("admin:ViewAudit"),
    global("admin:ManageUpdates"),
    // The installation's machines: join tokens, approving, draining and
    // retiring them (decisions 0029 and 0066).
    global("admin:ManageMachines"),
    // Loading an entity's configuration release uploaded in the browser
    // and sowing its seed from Settings (decision 0114): explicit only.
    global("admin:LoadConfiguration"),
];

/// The actions only a statement naming them exactly allows: no wildcard
/// (`*`, `admin:*`) and not the `admin` role (decision 0114, the user's
/// ruling of 2026-12-28: outside the default administrator policy). A
/// wildcard still denies them.
pub const EXPLICIT_ONLY: [&str; 1] = ["admin:LoadConfiguration"];

/// Whether `action` is allowed only by its exact name.
pub fn explicit_only(action: &str) -> bool {
    EXPLICIT_ONLY.contains(&action)
}

/// The action named `name`, if the catalog has it.
pub fn action(name: &str) -> Option<Action> {
    ACTIONS.iter().copied().find(|a| a.name == name)
}

// The names the code checks, so a typo is a compile error.
pub const CONFIGURE: &str = "admin:Configure";
pub const MANAGE_USERS: &str = "admin:ManageUsers";
pub const MANAGE_POLICIES: &str = "admin:ManagePolicies";
pub const VIEW_AUDIT: &str = "admin:ViewAudit";
pub const MANAGE_UPDATES: &str = "admin:ManageUpdates";
pub const MANAGE_MACHINES: &str = "admin:ManageMachines";
pub const LOAD_CONFIGURATION: &str = "admin:LoadConfiguration";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_kinds_known() {
        for (i, a) in ACTIONS.iter().enumerate() {
            assert!(ACTIONS[..i].iter().all(|b| b.name != a.name), "{}", a.name);
            assert!(a.resource.is_none_or(|k| RESOURCE_KINDS.contains(&k)));
        }
        for name in [
            CONFIGURE,
            MANAGE_USERS,
            MANAGE_POLICIES,
            VIEW_AUDIT,
            MANAGE_UPDATES,
            MANAGE_MACHINES,
            LOAD_CONFIGURATION,
        ] {
            assert!(action(name).is_some(), "{name}");
        }
    }
}
