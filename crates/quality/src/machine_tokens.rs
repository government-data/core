//! Who calls the core's internal routes with a machine token (decisions
//! 0066 and 0090): the token's client, and the machine its certificate
//! named when the client stands for a role's machines. Every internal
//! route (bundles, reports, values, tokens, sources, grants) asks it.

/// Which machine a token belongs to (the installation's OIDC provider).
pub trait MachineTokens: Send + Sync {
    /// Who a live machine token of the route's audience was given to.
    fn client(&self, token: &str) -> Option<MachineCaller>;
}

/// A machine token's client, and the machine its certificate named when
/// the client stands for a role's machines (decision 0066, point 6; the
/// token's `machine` claim). A client with a secret has none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineCaller {
    pub client: String,
    pub machine: Option<String>,
}

impl MachineCaller {
    /// How the caller is recorded and what its runs are named after:
    /// `<client>`, or `<client>/<machine>` as a role's client is shared by
    /// its machines. Neither a client id nor a machine's name holds a `/`.
    pub fn worker_prefix(&self) -> String {
        match &self.machine {
            Some(machine) => format!("{}/{machine}", self.client),
            None => self.client.clone(),
        }
    }
}
