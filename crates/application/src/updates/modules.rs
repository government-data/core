//! The installed modules, as the update agent tells them (decision 0003):
//! the whole list each time (`PUT /updater/v1/modules`), each with its
//! version and, when its manifest declares one, its drain path. The drain
//! asks every module that has a drain path ([`UpdatesService::installed_modules`]).
//! A module with a route also tells its path and, with a menu entry, the
//! entry the apps menu shows ([`super::module_menu`]).

use serde::{Deserialize, Serialize};

use super::module_events::{self, ModuleEvents};
use super::module_hosts;
use super::module_menu::{self, MenuRequires, ModuleMenu, Refusal};
use super::module_permissions::{self, ModulePermissions};
use super::module_roles::{self, ModuleRole};
use super::{UpdatesError, UpdatesService};

/// The longest name, version or drain path taken.
const MAX_LEN: usize = 200;

/// The most capabilities a module may say it provides.
const MAX_PROVIDES: usize = 16;

/// An installed module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledModule {
    /// Its folder's name: lower-case letters, digits and `-`.
    pub name: String,
    pub version: String,
    /// Where it answers its drain (`/…`), `None` when it declares none.
    #[serde(default)]
    pub drain_path: Option<String>,
    /// The path its route serves on the web entry point (`/docs`), `None`
    /// without a route.
    #[serde(default)]
    pub route_path: Option<String>,
    /// Its entry in the apps menu, `None` without one.
    #[serde(default)]
    pub menu: Option<ModuleMenu>,
    /// Its actions and managed policies, `None` when it declares none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<ModulePermissions>,
    /// The capabilities it provides (`lake`), as its manifest names them:
    /// how the core knows a module's data is the one it replicates
    /// without naming the module (decision 0078).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provides: Vec<String>,
    /// Its machine roles, with their images and files (quality-sdk
    /// decision 0013), none when it declares none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<ModuleRole>,
    /// Every role its manifest declares, told in `roles` or not
    /// (`every-machine` for its `every_machine` one); `None` from an older
    /// agent. A role declared and not in `roles` is one the agent could not
    /// tell (a folder its `compose.yml` mounts missing from the package):
    /// the core withholds it, and a joined machine of that role keeps the
    /// module it runs rather than remove it ([`super::RegistryGrant`]'s
    /// `withheld`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_roles: Option<Vec<String>>,
    /// Where it answers whether a module may be removed (quality-sdk
    /// decision 0015), `None` when it declares none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removal_path: Option<String>,
    /// The topics it provides, with their schemas, and consumes
    /// (quality-sdk decision 0017), `None` when it declares none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events: Option<ModuleEvents>,
    /// Hosts of the internal domain passed through to its services
    /// (quality-sdk decision 0019 point 6), none when it declares none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub internal_hosts: Vec<super::module_hosts::InternalHost>,
    /// The capabilities it provides with their versions and properties
    /// (quality-sdk decision 0019 point 6); none from an older agent,
    /// which tells `provides` only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<super::module_hosts::ProvidedCapability>,
}

impl UpdatesService {
    /// Replace the installed modules with `modules` (the agent sends the
    /// whole list; sending it again changes nothing).
    pub async fn set_modules(&self, mut modules: Vec<InstalledModule>) -> Result<(), UpdatesError> {
        for m in &mut modules {
            if let Some(menu) = &mut m.menu {
                menu.drop_invalid_frame(&m.name);
            }
        }
        check(&modules).map_err(|e| UpdatesError::Invalid("modules", e))?;
        self.compile_events(&modules)
            .map_err(|e| UpdatesError::Invalid("modules", e))?;
        let before = self.store.modules().await.unwrap_or_default();
        self.store
            .save_modules(&modules)
            .await
            .map_err(UpdatesError::Unavailable)?;
        for gone in removed_modules(&before, &modules) {
            self.forget_module_notifications(&gone).await;
        }
        self.rename_permissions(&modules).await;
        Ok(())
    }

    /// Rewrite what names a module's renamed actions and policies (their
    /// `formerly`), so custom policies keep allowing what they did. Logged
    /// when it could not be done: the agent tells the modules again at its
    /// next round, and the rewrite is done then.
    async fn rename_permissions(&self, modules: &[InstalledModule]) {
        for m in modules {
            let Some(renames) = m.permissions.as_ref().map(ModulePermissions::renames) else {
                continue;
            };
            if renames.is_empty() {
                continue;
            }
            match self.store.rename_permissions(&renames).await {
                Ok((0, 0)) => {}
                Ok((policies, attachments)) => tracing::info!(
                    module = %m.name,
                    policies,
                    attachments,
                    "custom policies and attachments naming a renamed action or policy rewritten"
                ),
                Err(e) => tracing::warn!(
                    module = %m.name,
                    error = %e,
                    "custom policies naming a renamed action or policy not rewritten"
                ),
            }
        }
    }

    /// Take `module`'s notifications out of the bell (decision 0113: it was
    /// removed or purged; it may not write again while not installed).
    /// Logged when it could not be done: they then age out as before.
    pub async fn forget_module_notifications(&self, module: &str) {
        let Some(store) = &self.notifications else {
            return;
        };
        match store.remove_producer(module).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(
                module,
                removed = n,
                "a removed module's notifications taken out"
            ),
            Err(e) => {
                tracing::warn!(module, error = %e, "a removed module's notifications not taken out")
            }
        }
    }

    /// The installed modules as last told; none before the agent tells.
    pub async fn installed_modules(&self) -> Result<Vec<InstalledModule>, String> {
        self.store.modules().await
    }

    /// Every module's permissions the core keeps, a removed module's
    /// included until it is purged (quality-sdk decision 0009).
    pub async fn declared_modules(&self) -> Result<Vec<DeclaredModule>, String> {
        let installed: std::collections::BTreeSet<String> = self
            .store
            .modules()
            .await?
            .into_iter()
            .map(|m| m.name)
            .collect();
        let kept = self.store.module_permissions().await?;
        let labels = self.store.module_labels().await?;
        Ok(kept
            .into_iter()
            .map(|(name, permissions)| DeclaredModule {
                installed: installed.contains(&name),
                permissions: super::module_labels::rendered(permissions, labels.get(&name)),
                name,
            })
            .collect())
    }
}

impl UpdatesService {
    /// Forget a module's permissions (its purge): its actions leave the
    /// catalog. Its policies' assignments are the platform's to delete.
    pub async fn forget_module_permissions(&self, module: &str) -> Result<(), String> {
        self.store.forget_module_permissions(module).await
    }
}

/// The modules `before` names that `after` does not (removed): never the
/// core's own name, whose notifications are the core's.
fn removed_modules(before: &[InstalledModule], after: &[InstalledModule]) -> Vec<String> {
    before
        .iter()
        .filter(|b| b.name != "core" && !after.iter().any(|a| a.name == b.name))
        .map(|b| b.name.clone())
        .collect()
}

/// A module's actions and managed policies as the core keeps them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredModule {
    pub name: String,
    /// Whether the installed list names it now.
    pub installed: bool,
    pub permissions: ModulePermissions,
}

fn check(modules: &[InstalledModule]) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    for m in modules {
        if !is_name(&m.name) {
            return Err(texts::tr!("app.updates.modules.badName"));
        }
        if !seen.insert(m.name.as_str()) {
            return Err(texts::tr!("app.updates.modules.repeated", name = m.name));
        }
        let version = m.version.trim();
        if version.is_empty() || version.len() > MAX_LEN || version.chars().any(char::is_control) {
            return Err(texts::tr!("app.updates.modules.badVersion", name = m.name));
        }
        if let Some(path) = &m.drain_path {
            if !is_drain_path(path) {
                return Err(texts::tr!(
                    "app.updates.modules.badDrainPath",
                    name = m.name
                ));
            }
        }
        if m.removal_path.as_deref().is_some_and(|p| !is_drain_path(p)) {
            return Err(texts::tr!(
                "app.updates.modules.badRemovalPath",
                name = m.name
            ));
        }
        if m.provides.len() > MAX_PROVIDES || !m.provides.iter().all(|c| is_name(c)) {
            return Err(texts::tr!("app.updates.modules.badProvides", name = m.name));
        }
        match module_menu::check(m.route_path.as_deref(), m.menu.as_ref()) {
            Ok(()) => {}
            Err(Refusal::BadRoutePath) => {
                return Err(texts::tr!(
                    "app.updates.modules.badRoutePath",
                    name = m.name
                ))
            }
            Err(Refusal::MenuWithoutRoute) => {
                return Err(texts::tr!(
                    "app.updates.modules.menuWithoutRoute",
                    name = m.name
                ))
            }
            Err(Refusal::BadMenu) => {
                return Err(texts::tr!("app.updates.modules.badMenu", name = m.name))
            }
        }
        let requires = m
            .menu
            .as_ref()
            .and_then(|menu| menu.requires.as_ref())
            .map(MenuRequires::actions);
        module_permissions::check(&m.name, m.permissions.as_ref(), requires)
            .map_err(|refusal| permissions_refusal(&m.name, refusal))?;
        module_roles::check(&m.roles).map_err(|refusal| roles_refusal(&m.name, refusal))?;
        module_events::check(&m.name, m.events.as_ref())
            .map_err(|refusal| module_events::refusal_text(&m.name, refusal))?;
    }
    module_hosts::check(modules).map_err(hosts_refusal)
}

fn hosts_refusal(refusal: module_hosts::Refusal) -> String {
    use module_hosts::Refusal as R;
    match refusal {
        R::BadHost(name, prefix) => texts::tr!(
            "app.updates.modules.badInternalHost",
            name = name,
            prefix = prefix
        ),
        R::TakenHost(name, prefix) => texts::tr!(
            "app.updates.modules.takenInternalHost",
            name = name,
            prefix = prefix
        ),
        R::BadCapability(name) => {
            texts::tr!("app.updates.modules.badCapability", name = name)
        }
    }
}

fn roles_refusal(module: &str, refusal: module_roles::Refusal) -> String {
    use module_roles::Refusal as R;
    match refusal {
        R::TooMany => texts::tr!("app.updates.modules.tooManyRoles", name = module),
        R::BadName(role) => texts::tr!("app.updates.modules.badRole", name = module, role = role),
        R::Reserved(role) => {
            texts::tr!(
                "app.updates.modules.reservedRole",
                name = module,
                role = role
            )
        }
        R::Repeated(role) => {
            texts::tr!(
                "app.updates.modules.repeatedRole",
                name = module,
                role = role
            )
        }
        R::BadServices(role) => {
            texts::tr!(
                "app.updates.modules.badRoleServices",
                name = module,
                role = role
            )
        }
        R::BadImages(role) => {
            texts::tr!(
                "app.updates.modules.badRoleImages",
                name = module,
                role = role
            )
        }
        R::BadFile(role) => {
            texts::tr!(
                "app.updates.modules.badRoleFile",
                name = module,
                role = role
            )
        }
        R::FilesTooLarge => texts::tr!("app.updates.modules.roleFilesTooLarge", name = module),
    }
}

fn permissions_refusal(module: &str, refusal: module_permissions::Refusal) -> String {
    use module_permissions::Refusal as R;
    match refusal {
        R::ForeignName(n) => {
            texts::tr!("app.updates.modules.foreignName", name = module, action = n)
        }
        R::CoreAction(n) => texts::tr!("app.updates.modules.coreAction", name = module, action = n),
        R::Repeated(n) => texts::tr!(
            "app.updates.modules.repeatedAction",
            name = module,
            action = n
        ),
        R::BadDescription(n) => {
            texts::tr!(
                "app.updates.modules.badDescription",
                name = module,
                action = n
            )
        }
        R::BadLabels => texts::tr!("app.updates.modules.badLabels", name = module),
        R::BadResourceKind(n) => texts::tr!(
            "app.updates.modules.badResourceKind",
            name = module,
            action = n
        ),
        R::UnknownAction(n) => {
            texts::tr!(
                "app.updates.modules.unknownAction",
                name = module,
                action = n
            )
        }
    }
}

pub(super) fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= MAX_LEN
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// An absolute path with no query, no fragment and no `..` or empty
/// segment, so that it stays under the module's own prefix.
fn is_drain_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    path.len() <= MAX_LEN
        && !rest.is_empty()
        && rest
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != "..")
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.'))
}

#[cfg(test)]
#[path = "modules_tests.rs"]
mod tests;
