//! The registry's pull credential (quality-sdk decision 0013): the update
//! agent asks the installation's registry for a token (it lasts 12 hours)
//! and hands it here (`PUT /updater/v1/registry`); the core passes it only
//! to joined machines of a role an installed module declares. It is kept
//! **in memory only**, replaced by each one handed, forgotten at its
//! expiry: never in the database, a log, the audit or an answer but the
//! machines'.

use std::sync::{Arc, RwLock};

use chrono::{DateTime, Duration, Utc};

use super::{UpdatesError, UpdatesService};

/// The longest a token may still last when handed: the registry's 12
/// hours, and 5 minutes of clocks apart.
pub(super) const MAX_TOKEN_LIFE: Duration = Duration::minutes(12 * 60 + 5);

/// A registry token as the agent hands it.
#[derive(Clone, PartialEq, Eq)]
pub struct RegistryToken {
    /// The registry's DNS name and port when not 443 (`host[:port]`),
    /// with no scheme or path.
    pub host: String,
    /// Both empty for a registry read anonymously, or one that knows the
    /// machine by its certificate (sdk decision 0033): no login then.
    pub username: String,
    pub password: String,
    pub expires_at: DateTime<Utc>,
}

impl std::fmt::Debug for RegistryToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegistryToken")
            .field("host", &self.host)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// The token held, shared by every clone of the service.
#[derive(Default)]
pub(super) struct Held(Arc<RwLock<Option<RegistryToken>>>);

impl Clone for Held {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl UpdatesService {
    /// Hold `token` in place of the one before; an invalid one is refused
    /// and the one before is kept.
    pub fn hold_registry_token(&self, token: RegistryToken) -> Result<(), UpdatesError> {
        check(&token, Utc::now()).map_err(|e| UpdatesError::Invalid("registry", e))?;
        *self.registry.0.write().unwrap_or_else(|p| p.into_inner()) = Some(token);
        Ok(())
    }

    /// The token held, if it has not expired; an expired one is forgotten.
    pub fn registry_token(&self) -> Option<RegistryToken> {
        let now = Utc::now();
        let mut held = self.registry.0.write().unwrap_or_else(|p| p.into_inner());
        if held.as_ref().is_some_and(|t| t.expires_at <= now) {
            *held = None;
        }
        held.clone()
    }
}

/// What a joined machine of a role gets: the token held, the images of
/// every installed module's role of that name (sorted, each once), and
/// each such module with the role's services and files, by name.
#[derive(Clone, PartialEq, Eq)]
pub struct RegistryGrant {
    pub token: RegistryToken,
    pub images: Vec<String>,
    pub modules: Vec<RoleModule>,
    /// What the machine runs of the installation, in one value
    /// ([`super::role_rollout`]): it reports it back once it runs it.
    pub revision: String,
    /// Every installed module, by name: a module the machine runs that is
    /// not among them was removed from the installation, and the machine
    /// stops it.
    pub installed: Vec<String>,
    /// The installed modules that declare the machine's role but whose
    /// role the agent could not tell (so not in `modules`): the machine
    /// keeps what it runs of them, as it was (2026-12-24: the lake was
    /// removed from its machine when its package lacked a mounted folder).
    pub withheld: Vec<String>,
}

/// An installed module that declares a machine's role: what the machine
/// runs of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleModule {
    pub name: String,
    pub version: String,
    pub services: Vec<String>,
    pub files: Vec<super::RoleFile>,
    /// The role's resolved `IMAGE_*` values.
    pub env: std::collections::BTreeMap<String, String>,
    /// The role's declared secrets, as the agent handed them.
    pub secrets: super::RoleSecrets,
    /// The uid its containers run as, as the agent told it.
    pub uid: Option<u32>,
}

impl std::fmt::Debug for RegistryGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegistryGrant")
            .field("token", &self.token)
            .field("images", &self.images)
            .field("modules", &self.modules)
            .field("revision", &self.revision)
            .finish()
    }
}

/// Why a machine gets no token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrantRefusal {
    /// No installed module declares the role.
    NoSuchRole,
    /// No token is held, or it expired: ask again later.
    NoToken,
    Unavailable(String),
}

impl UpdatesService {
    /// The token and images for a machine of `role`: the union of every
    /// installed module's role of that name.
    pub async fn registry_grant(&self, role: &str) -> Result<RegistryGrant, GrantRefusal> {
        let (images, modules) = self
            .role_modules(role)
            .await?
            .ok_or(GrantRefusal::NoSuchRole)?;
        let token = self.registry_token().ok_or(GrantRefusal::NoToken)?;
        let revision = super::role_rollout::revision(&images, &modules);
        let (installed, withheld) = self
            .role_withheld(role)
            .await
            .map_err(GrantRefusal::Unavailable)?;
        Ok(RegistryGrant {
            token,
            images,
            modules,
            revision,
            installed,
            withheld,
        })
    }

    /// Every installed module's name, and those that declare `role` (or
    /// every machine) and were not told with it.
    pub(super) async fn role_withheld(
        &self,
        role: &str,
    ) -> Result<(Vec<String>, Vec<String>), String> {
        let modules = self.store.modules().await?;
        let installed = modules.iter().map(|m| m.name.clone()).collect();
        let withheld = modules
            .iter()
            .filter(|m| withholds(m, role))
            .map(|m| m.name.clone())
            .collect();
        Ok((installed, withheld))
    }

    /// The images (sorted, each once) and the modules (by name) a machine
    /// of `role` runs; `None` when no installed module declares the role.
    pub(super) async fn role_modules(
        &self,
        role: &str,
    ) -> Result<Option<(Vec<String>, Vec<RoleModule>)>, GrantRefusal> {
        let modules = self
            .store
            .modules()
            .await
            .map_err(GrantRefusal::Unavailable)?;
        let mut of_role: Vec<_> = modules
            .iter()
            .filter_map(|m| Some((m, for_machine(&m.roles, role)?)))
            .collect();
        if of_role.is_empty() {
            return Ok(None);
        }
        of_role.sort_by(|a, b| a.0.name.cmp(&b.0.name));
        let images: std::collections::BTreeSet<&String> =
            of_role.iter().flat_map(|(_, r)| &r.images).collect();
        let images = images.into_iter().cloned().collect();
        let modules = of_role
            .into_iter()
            .map(|(m, r)| RoleModule {
                name: m.name.clone(),
                version: m.version.clone(),
                secrets: self.role_secrets(&m.name, &r.name),
                services: r.services,
                files: r.files,
                env: r.env,
                uid: r.uid,
            })
            .collect();
        Ok(Some((images, modules)))
    }
}

/// Whether `m` declares `role` (or every machine) and the agent did not
/// tell it so: a machine of `role` gets nothing of it now, and keeps what
/// it runs.
fn withholds(m: &super::InstalledModule, role: &str) -> bool {
    let Some(declared) = &m.declared_roles else {
        return false;
    };
    let every = super::module_roles::EVERY_MACHINE;
    let named = |name: &str, every_machine: bool| {
        m.roles
            .iter()
            .any(|r| r.every_machine == every_machine && (every_machine || r.name == name))
    };
    (declared.iter().any(|d| d == role) && !named(role, false))
        || (declared.iter().any(|d| d == every) && !named(every, true))
}

/// What a machine of `role` runs of a module with `roles`: the role of
/// that name, with the module's `every_machine` role's services, images,
/// files and values added (quality-sdk decision 0019 point 5); the
/// `every_machine` role alone when none has that name; none without either.
fn for_machine(roles: &[super::ModuleRole], role: &str) -> Option<super::ModuleRole> {
    let named = roles.iter().find(|r| r.name == role && !r.every_machine);
    let every = roles.iter().find(|r| r.every_machine);
    match (named, every) {
        (Some(n), Some(e)) => {
            let mut both = n.clone();
            let add = |to: &mut Vec<String>, from: &[String]| {
                for x in from {
                    if !to.contains(x) {
                        to.push(x.clone());
                    }
                }
            };
            add(&mut both.services, &e.services);
            add(&mut both.images, &e.images);
            for f in &e.files {
                if !both.files.iter().any(|g| g.path == f.path) {
                    both.files.push(f.clone());
                }
            }
            for (k, v) in &e.env {
                both.env.entry(k.clone()).or_insert_with(|| v.clone());
            }
            Some(both)
        }
        (Some(only), None) | (None, Some(only)) => Some(only.clone()),
        (None, None) => None,
    }
}

impl UpdatesService {
    /// The machine roles the installed modules' `topology` declares,
    /// sorted, each once: what Settings → Machines offers to join (R3 of
    /// 2026-11-29).
    pub async fn declared_roles(&self) -> Result<Vec<String>, String> {
        let modules = self.store.modules().await?;
        let roles: std::collections::BTreeSet<String> = modules
            .iter()
            .flat_map(|m| m.roles.iter().filter(|r| !r.every_machine))
            .map(|r| r.name.clone())
            .collect();
        Ok(roles.into_iter().collect())
    }
}

fn check(token: &RegistryToken, now: DateTime<Utc>) -> Result<(), String> {
    if !is_registry_host(&token.host) {
        return Err(texts::tr!("app.updates.registry.badHost"));
    }
    let printable = |s: &str, space: bool| {
        s.chars()
            .all(|c| c.is_ascii_graphic() || (space && c == ' '))
    };
    // No login at all: an anonymous registry, or one of certificates.
    let anonymous = token.username.is_empty() && token.password.is_empty();
    if !anonymous {
        if !(1..=64).contains(&token.username.len()) || !printable(&token.username, false) {
            return Err(texts::tr!("app.updates.registry.badUsername"));
        }
        if !(1..=16384).contains(&token.password.len()) || !printable(&token.password, true) {
            return Err(texts::tr!("app.updates.registry.badPassword"));
        }
    }
    if token.expires_at <= now || token.expires_at > now + MAX_TOKEN_LIFE {
        return Err(texts::tr!("app.updates.registry.badExpiry"));
    }
    Ok(())
}

/// A DNS name, and a port 1 to 65535 when one is given (`host:5000`).
fn is_registry_host(host: &str) -> bool {
    match host.split_once(':') {
        Some((name, port)) => {
            is_dns_name(name)
                && !port.starts_with('0')
                && port.chars().all(|c| c.is_ascii_digit())
                && port.parse::<u16>().is_ok_and(|p| p > 0)
        }
        None => is_dns_name(host),
    }
}

/// A DNS name: at most 253, labels of letters, digits and `-` that neither
/// start nor end with `-`.
fn is_dns_name(host: &str) -> bool {
    host.len() <= 253
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::updates::tests::MemoryMaintenance;

    pub(crate) fn token(lasts: Duration) -> RegistryToken {
        RegistryToken {
            host: "123456789012.dkr.ecr.us-east-1.amazonaws.com".into(),
            username: "AWS".into(),
            password: "c2VjcmV0".into(),
            expires_at: Utc::now() + lasts,
        }
    }

    fn service() -> UpdatesService {
        UpdatesService::new(Arc::new(MemoryMaintenance::default()))
    }

    #[test]
    fn a_token_is_held_by_every_clone_and_replaced_by_the_next() {
        let service = service();
        assert_eq!(service.registry_token(), None, "none before the agent");
        let first = token(Duration::hours(12));
        service.hold_registry_token(first.clone()).unwrap();
        assert_eq!(service.clone().registry_token(), Some(first));
        let next = RegistryToken {
            password: "bmV4dA==".into(),
            ..token(Duration::hours(6))
        };
        service.hold_registry_token(next.clone()).unwrap();
        assert_eq!(service.registry_token(), Some(next));
    }

    #[test]
    fn an_invalid_token_is_refused_and_the_one_held_kept() {
        let service = service();
        let held = token(Duration::hours(1));
        service.hold_registry_token(held.clone()).unwrap();
        let long = "a".repeat(64);
        let bad = [
            RegistryToken {
                host: "https://registry".into(),
                ..token(Duration::hours(1))
            },
            RegistryToken {
                host: "registry:".into(),
                ..token(Duration::hours(1))
            },
            RegistryToken {
                host: "registry:65536".into(),
                ..token(Duration::hours(1))
            },
            RegistryToken {
                host: "registry:0".into(),
                ..token(Duration::hours(1))
            },
            RegistryToken {
                host: "registry:5000:1".into(),
                ..token(Duration::hours(1))
            },
            RegistryToken {
                username: String::new(),
                password: "only-a-password".into(),
                ..token(Duration::hours(1))
            },
            RegistryToken {
                host: "registry/path".into(),
                ..token(Duration::hours(1))
            },
            RegistryToken {
                host: format!("{long}.com"),
                ..token(Duration::hours(1))
            },
            RegistryToken {
                username: String::new(),
                ..token(Duration::hours(1))
            },
            RegistryToken {
                username: "A WS".into(),
                ..token(Duration::hours(1))
            },
            RegistryToken {
                username: "a".repeat(65),
                ..token(Duration::hours(1))
            },
            RegistryToken {
                password: String::new(),
                ..token(Duration::hours(1))
            },
            RegistryToken {
                password: "ñ".into(),
                ..token(Duration::hours(1))
            },
            RegistryToken {
                password: "a".repeat(16385),
                ..token(Duration::hours(1))
            },
            token(Duration::seconds(-1)),
            token(Duration::minutes(12 * 60 + 6)),
        ];
        for t in bad {
            let refused = service.hold_registry_token(t.clone());
            assert!(
                matches!(refused, Err(UpdatesError::Invalid("registry", _))),
                "{t:?}"
            );
        }
        assert_eq!(service.registry_token(), Some(held));
    }

    /// A registry of any host and port, read with no login (sdk decision
    /// 0033): held, its empty login handed on as it is.
    #[test]
    fn a_registry_with_a_port_and_no_login_is_held() {
        let service = service();
        let anonymous = RegistryToken {
            host: "registry.example.org:5000".into(),
            username: String::new(),
            password: String::new(),
            ..token(Duration::hours(12))
        };
        service.hold_registry_token(anonymous.clone()).unwrap();
        assert_eq!(service.registry_token(), Some(anonymous));
        let basic = RegistryToken {
            host: "registry.example.org:443".into(),
            username: "puller".into(),
            ..token(Duration::hours(1))
        };
        service.hold_registry_token(basic.clone()).unwrap();
        assert_eq!(service.registry_token(), Some(basic));
    }

    #[test]
    fn an_expired_token_is_forgotten() {
        let service = service();
        let soon = token(Duration::milliseconds(50));
        service.hold_registry_token(soon).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(80));
        assert_eq!(service.registry_token(), None);
    }

    #[tokio::test]
    async fn a_role_gets_the_union_of_its_modules_images() {
        use crate::updates::module_roles::tests::role;
        use crate::updates::InstalledModule;
        let service = service();
        let module = |name: &str, images: &[&str]| -> InstalledModule {
            let mut lake = role("lake");
            lake.images = images.iter().map(|i| (*i).to_string()).collect();
            serde_json::from_value(serde_json::json!({
                "name": name, "version": "1.0.0", "roles": [lake]
            }))
            .unwrap()
        };
        let digest = |d: char| format!("h/a/b@sha256:{}", d.to_string().repeat(64));
        let (a, b, c) = (digest('a'), digest('b'), digest('c'));
        let first = module("lake-rustfs", &[&b, &a]);
        let second = module("lake-tools", &[&c, &a]);
        service.set_modules(vec![first, second]).await.unwrap();
        assert_eq!(
            service.registry_grant("lake").await,
            Err(GrantRefusal::NoToken),
            "no token yet"
        );
        service
            .hold_registry_token(token(Duration::hours(1)))
            .unwrap();
        let grant = service.registry_grant("lake").await.unwrap();
        assert_eq!(grant.images, [a, b, c]);
        let names: Vec<_> = grant.modules.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["lake-rustfs", "lake-tools"], "by name");
        assert_eq!(grant.modules[0].services, ["rustfs", "gate"]);
        for other in ["worker", "app", "updater"] {
            assert_eq!(
                service.registry_grant(other).await,
                Err(GrantRefusal::NoSuchRole),
                "{other}"
            );
        }
    }

    #[test]
    fn a_machine_gets_its_role_with_the_every_machine_role_added() {
        use crate::updates::module_roles::tests::{file, role};
        let mut lake = role("lake");
        lake.files = vec![file("compose.yml", b"a")];
        let mut every = role("every-machine");
        every.every_machine = true;
        every.services = vec!["alloy".into(), "gate".into()];
        every.files = vec![file("compose.yml", b"a"), file("alloy/config.alloy", b"b")];
        let roles = [lake.clone(), every.clone()];
        let both = super::for_machine(&roles, "lake").unwrap();
        assert_eq!(both.services, ["rustfs", "gate", "alloy"]);
        let paths: Vec<_> = both.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["compose.yml", "alloy/config.alloy"]);
        assert_eq!(super::for_machine(&roles, "worker"), Some(every.clone()));
        assert_eq!(super::for_machine(&roles, "every-machine"), Some(every));
        assert_eq!(super::for_machine(&[lake], "worker"), None);
    }

    /// 2026-12-24: lake-rustfs's lake role was not told (its package
    /// lacked a mounted folder): the lake machine is told it is withheld,
    /// so it keeps the lake running instead of removing it.
    #[tokio::test]
    async fn a_declared_role_not_told_is_withheld_and_every_module_named() {
        use crate::updates::module_roles::tests::role;
        use crate::updates::InstalledModule;
        let service = service();
        let mut every = role("every-machine");
        every.every_machine = true;
        every.services = vec!["alloy".into()];
        let observability: InstalledModule = serde_json::from_value(serde_json::json!({
            "name": "observability", "version": "0.1.0", "roles": [every],
            "declared_roles": ["every-machine"]
        }))
        .unwrap();
        let lake: InstalledModule = serde_json::from_value(serde_json::json!({
            "name": "lake-rustfs", "version": "0.8.1", "roles": [],
            "declared_roles": ["lake", "lake-replica"]
        }))
        .unwrap();
        let docs: InstalledModule = serde_json::from_value(serde_json::json!({
            "name": "docs", "version": "0.8.0"
        }))
        .unwrap();
        service
            .set_modules(vec![observability, lake, docs])
            .await
            .unwrap();
        service
            .hold_registry_token(token(Duration::hours(1)))
            .unwrap();
        let grant = service.registry_grant("lake").await.unwrap();
        let names: Vec<_> = grant.modules.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["observability"]);
        assert_eq!(grant.withheld, ["lake-rustfs"]);
        assert_eq!(grant.installed, ["observability", "lake-rustfs", "docs"]);
        let worker = service.registry_grant("trino-worker").await.unwrap();
        assert!(worker.withheld.is_empty(), "{:?}", worker.withheld);
    }

    #[test]
    fn the_debug_shows_no_password() {
        let shown = format!("{:?}", token(Duration::hours(1)));
        assert!(!shown.contains("c2VjcmV0"), "{shown}");
        assert!(shown.contains("amazonaws.com"));
    }
}
