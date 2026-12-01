//! The job grants route (decision 0090, point 7.2; rulings 84 and 97):
//! `GET /internal/quality/v1/job-grants`, which the Trino rules merge asks
//! with a machine token of the core's audience, filled from the catalog's
//! `main`, with the people's grants (decision 0089) and each open console
//! run's. Not served without the OIDC provider or the catalog. Beside it,
//! `POST /internal/quality/v1/silver-reads` (decision 0089's amendment):
//! the same caller reports each person's read of silver through Trino,
//! recorded in the audit; served with the provider alone.

use std::sync::Arc;

use application::PlatformService;
use auth_gateway::AuthorizationServer;
use axum::Router;
use domain::{AdminId, AuditRepository, NewSilverRead};
use infrastructure::{PgAuditRepository, PgPool};
use quality::catalog::Catalog;
use quality::silver_reads_api::{SilverRead, SilverReadLog};

/// The machine tokens the route takes: the core's audience (ruling 97).
struct CoreTokens(AuthorizationServer);

impl quality::machine_tokens::MachineTokens for CoreTokens {
    fn client(&self, token: &str) -> Option<quality::machine_tokens::MachineCaller> {
        let (client, machine) = self
            .0
            .machine_caller(token, quality::job_grants_api::AUDIENCE)?;
        Some(quality::machine_tokens::MachineCaller { client, machine })
    }
}

/// The reads of silver, as `admin_audit_events` keeps them.
struct AuditedReads(Arc<dyn AuditRepository>);

#[async_trait::async_trait]
impl SilverReadLog for AuditedReads {
    async fn record(&self, read: &SilverRead) -> Result<bool, String> {
        self.0
            .record_silver_read(&silver_read(read))
            .await
            .map(|id| id.is_some())
            .map_err(|e| e.to_string())
    }
}

fn silver_read(read: &SilverRead) -> NewSilverRead {
    NewSilverRead {
        admin_id: AdminId::new(read.account.clone()),
        reporter: read.reporter.clone(),
        dataset: read.dataset.clone(),
        query_id: read.query_id.clone(),
        statement_digest: read.statement_digest.clone(),
        rows_shown: read.rows,
        fields_shown: read.columns.clone(),
        ip: read.ip.clone(),
        user_agent: read.source.clone(),
        occurred_at: read.at,
    }
}

/// The routes: nothing without a provider, the reads of silver without a
/// catalog.
pub(crate) fn routes(
    provider: Option<AuthorizationServer>,
    pool: &PgPool,
    admins: Arc<dyn auth_gateway::AdminRepository>,
    platform: PlatformService,
) -> Result<Router, Box<dyn std::error::Error>> {
    let Some(p) = provider else {
        return Ok(Router::new());
    };
    let reads = quality::silver_reads_api::routes(
        Arc::new(CoreTokens(p.clone())),
        Arc::new(AuditedReads(Arc::new(PgAuditRepository::new(pool.clone())))),
    );
    let Some(dolt) = crate::catalog_wiring::DoltSnapshots::from_env()? else {
        return Ok(reads);
    };
    let catalog: Arc<dyn Catalog> = dolt;
    let people = Arc::new(application::platform::PlatformGrantees::new(
        admins, platform,
    ));
    Ok(quality::job_grants_api::routes_with_consoles(
        catalog,
        Arc::new(CoreTokens(p)),
        Some(people),
        pool.clone(),
    )
    .merge(reads))
}
