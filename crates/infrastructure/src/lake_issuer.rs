//! The platform's STS issuer for the main lake, at the endpoint the lake
//! answers on now (decision 0091, point 4, as amended 2026-12-01):
//! `LAKE_ENDPOINT` when set, else the gate of the main lake's approved
//! machine, `https://<machine>`, found in the registry at each call. A lake
//! approved after the API started gives jobs their credentials without a
//! restart. The clients made for an endpoint are kept until it changes,
//! with the catalog prefixes they learnt. Without an endpoint, a call is
//! `Unavailable`, as the main lake's adapter is (`lake_admins`).

use std::sync::{Arc, Mutex};

use application::lake::{LakeError, LakeProperties};
use auth_gateway::{Machine, MachineRegistry};

use crate::lake_catalog::TableLookup;
use crate::lake_http::LakeClient;
use crate::lake_objects::ManifestWriter;
use crate::lake_sts::StsIssuer;

/// Where the main lake answers: `set` (`LAKE_ENDPOINT`) when it is, else
/// the gate of the main lake's approved machine in `all`, if there is one.
pub fn main_lake_endpoint(set: Option<&str>, all: &[Machine]) -> Option<String> {
    match set {
        Some(set) => Some(set.to_string()),
        None => application::main_lake_machine(all).map(|m| application::lake_gate_url(&m.name)),
    }
}

/// The clients of one endpoint: STS, the catalog and the objects.
#[derive(Debug, Clone)]
pub(crate) struct LakeClients {
    pub(crate) issuer: StsIssuer,
    pub(crate) catalog: TableLookup,
    pub(crate) objects: ManifestWriter,
}

/// The issuer of the main lake, wherever it answers now.
pub struct MainLakeIssuer {
    set: Option<String>,
    registry: Option<Arc<dyn MachineRegistry>>,
    drbd: Option<Arc<dyn auth_gateway::LakeDrbdStore>>,
    http: LakeClient,
    declared: fn(&str) -> LakeProperties,
    properties: LakeProperties,
    access_key: String,
    secret_key: String,
    current: Mutex<Option<(String, LakeClients)>>,
}

impl std::fmt::Debug for MainLakeIssuer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MainLakeIssuer")
            .field("set", &self.set)
            .field("registry", &self.registry.is_some())
            .finish_non_exhaustive()
    }
}

impl MainLakeIssuer {
    /// An issuer with the issuer's keys, for a lake that declares
    /// `declared(endpoint)` at each endpoint; it reaches no lake until it
    /// is given one ([`Self::at`]) or a registry to find it in.
    pub fn new(
        http: impl Into<LakeClient>,
        declared: fn(&str) -> LakeProperties,
        access_key: &str,
        secret_key: &str,
    ) -> Self {
        Self {
            set: None,
            registry: None,
            drbd: None,
            http: http.into(),
            declared,
            properties: declared(""),
            access_key: access_key.into(),
            secret_key: secret_key.into(),
            current: Mutex::new(None),
        }
    }

    /// The main lake at `endpoint` (`LAKE_ENDPOINT`), if set and not blank:
    /// it wins over the registry.
    pub fn at(mut self, endpoint: Option<String>) -> Self {
        self.set = endpoint.filter(|e| !e.trim().is_empty());
        if let Some(set) = &self.set {
            self.properties = (self.declared)(set);
        }
        self
    }

    /// Without an endpoint set, the main lake is on its approved machine in
    /// `registry`, looked up at each call.
    pub fn finding_main_lake_in(mut self, registry: Arc<dyn MachineRegistry>) -> Self {
        self.registry = Some(registry);
        self
    }

    /// Following the lake's DRBD nodes (core decision 0109): once the main
    /// lake's machine runs DRBD, the lake is reached at its stable name,
    /// whichever machine holds it, the first one retired included.
    pub fn following_drbd(mut self, drbd: Arc<dyn auth_gateway::LakeDrbdStore>) -> Self {
        self.drbd = Some(drbd);
        self
    }

    /// What the lake declares. Its endpoints are those set, or empty: the
    /// ones in use are found at each call.
    pub fn properties(&self) -> &LakeProperties {
        &self.properties
    }

    /// Where the main lake answers now, if anywhere.
    pub async fn endpoint(&self) -> Result<Option<String>, LakeError> {
        let (None, Some(registry)) = (&self.set, &self.registry) else {
            return Ok(self.set.clone());
        };
        let all = registry.list().await;
        let all = all.map_err(|e| LakeError::Unavailable(format!("the machines: {e}")))?;
        if let (Some(drbd), Some(main)) = (&self.drbd, application::main_lake_machine(&all)) {
            match drbd.nodes().await {
                Ok(nodes)
                    if nodes.iter().any(|n| {
                        n.machine_id == main.id
                            && n.report.as_ref().is_some_and(auth_gateway::reported_up)
                    }) =>
                {
                    return Ok(Some(application::lake_gate_url(auth_gateway::LAKE_NAME)));
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "the lake's DRBD nodes: the main lake by its machine's name")
                }
            }
        }
        Ok(main_lake_endpoint(None, &all))
    }

    /// The clients of the main lake where it answers now.
    pub(crate) async fn clients(&self) -> Result<LakeClients, LakeError> {
        let Some(endpoint) = self.endpoint().await? else {
            return Err(LakeError::Unavailable(
                "no LAKE_ENDPOINT and no approved lake machine: the main lake's STS".into(),
            ));
        };
        Ok(self.clients_at(&endpoint))
    }

    /// The clients of `endpoint`: those kept if it has not changed.
    fn clients_at(&self, endpoint: &str) -> LakeClients {
        let mut current = self
            .current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((at, clients)) = current.as_ref() {
            if at == endpoint {
                return clients.clone();
            }
        }
        let issuer = StsIssuer::new(
            self.http.clone(),
            (self.declared)(endpoint),
            &self.access_key,
            &self.secret_key,
        );
        let clients = LakeClients {
            catalog: TableLookup::new(issuer.clone()),
            objects: ManifestWriter::new(issuer.clone()),
            issuer,
        };
        *current = Some((endpoint.to_string(), clients.clone()));
        clients
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use auth_gateway::{MachineId, MachineRole, MachineState};

    use super::*;

    fn machine(name: &str, role: MachineRole, state: MachineState) -> Machine {
        Machine {
            id: MachineId::new(name),
            name: name.into(),
            role,
            pool: None,
            state,
            version: None,
            cert_serial: None,
            cert_not_after: None,
            cert_serial_next: None,
            cert_not_after_next: None,
            created_at: SystemTime::UNIX_EPOCH,
            approved_at: None,
            approved_by: None,
            retired_at: None,
            retired_by: None,
            address: None,
            drives: None,
        }
    }

    fn issuer() -> MainLakeIssuer {
        MainLakeIssuer::new(
            reqwest::Client::new(),
            crate::rustfs_sts::properties,
            "ak",
            "sk",
        )
    }

    #[test]
    fn no_lake_before_one_is_approved() {
        let pending = [
            machine("lake-1", MachineRole::Lake, MachineState::Pending),
            machine("app", MachineRole::App, MachineState::Approved),
        ];
        assert_eq!(main_lake_endpoint(None, &pending), None);
        assert_eq!(main_lake_endpoint(None, &[]), None);
    }

    #[test]
    fn the_approved_lake_s_gate_once_approved() {
        let all = [
            machine("lake-2", MachineRole::Lake, MachineState::Approved),
            machine("lake-1", MachineRole::Lake, MachineState::Pending),
        ];
        let found = main_lake_endpoint(None, &all);
        assert_eq!(found.as_deref(), Some("https://lake-2"));
    }

    #[test]
    fn the_endpoint_set_wins() {
        let all = [machine("lake-1", MachineRole::Lake, MachineState::Approved)];
        let set = main_lake_endpoint(Some("https://lake.example"), &all);
        assert_eq!(set.as_deref(), Some("https://lake.example"));
    }

    #[tokio::test]
    async fn without_endpoint_or_registry_a_call_is_unavailable() {
        let none = issuer().at(Some("  ".into()));
        assert_eq!(none.endpoint().await, Ok(None));
        let refused = none.clients().await.unwrap_err();
        assert!(matches!(refused, LakeError::Unavailable(_)), "{refused:?}");
        let set = issuer().at(Some("https://lake.example".into()));
        assert_eq!(
            set.endpoint().await.unwrap().as_deref(),
            Some("https://lake.example")
        );
        let clients = set.clients().await.unwrap();
        assert_eq!(clients.issuer.endpoint(), "https://lake.example");
        assert_eq!(set.properties().s3_endpoint, "https://lake.example");
    }

    #[test]
    fn the_clients_are_kept_until_the_endpoint_changes() {
        let i = issuer();
        assert_eq!(i.properties().s3_endpoint, "");
        let first = i.clients_at("https://lake-1");
        assert_eq!(first.issuer.endpoint(), "https://lake-1");
        assert_eq!(
            first.issuer.properties().catalog_uri,
            "https://lake-1/iceberg"
        );
        let again = i.clients_at("https://lake-1");
        assert!(again.catalog.shares_prefixes(&first.catalog));
        let moved = i.clients_at("https://lake-2");
        assert_eq!(moved.issuer.endpoint(), "https://lake-2");
        assert!(!moved.catalog.shares_prefixes(&first.catalog));
    }
}
