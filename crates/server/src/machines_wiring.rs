//! The installation's machines (decisions 0029 and 0066): their use cases
//! over PostgreSQL, the administrators' routes, the route a machine joins
//! with, the one it renews its certificate with, the lake's gate, and Grafana's alerts
//! about the machines (0072); and what a new machine is installed with
//! (`/install/…`: `join.sh`, the CA, and its role's compose file, its
//! entrypoints and a lake's root keys for a usable join token), the join
//! command built for `APP_PUBLIC_URL`. The CA is read once, here, at start
//! (`CA_CERT_FILE`, `CA_KEY_FILE`): without one the server starts, no join
//! token is issued and no machine joins or renews; with only half of one
//! it does not start.
//!
//! `INTERNAL_CLIENT_CERT_HEADER=trusted` lets the renew route, the OIDC
//! provider's token endpoint, the lake's gate and the
//! alerts route read the client certificate Traefik's internal entry point
//! passes. Set it only where the API cannot be reached but through Traefik:
//! anyone who reaches the API directly could write that header. Unset, the
//! route answers 503.

use std::sync::Arc;

use application::MachinesService;
use auth_gateway::http::client_cert::ClientCertificates;
use auth_gateway::{AuthorizationServer, SessionService};
use infrastructure::auth_config::AuthConfig;
use infrastructure::ca::{Ca, X509CertificateReader};
use infrastructure::lake_admins::AdapterLakeAdmins;
use infrastructure::lake_http::LakeClient;
use infrastructure::mimir_series::{ProvidedSeries, MIMIR_TIMEOUT};
use infrastructure::{
    EmbeddedInstallFiles, PgAuditRepository, PgLakeRootKeys, PgMachineAlerts, PgMachineSessions,
    PgMachines, PgMaintenanceStore, PgPool, PgPoolPlans, RingJoinTokenMint, SecretBox, SystemClock,
};

use crate::config::{env_value, public_url_from_env};
use crate::replication_wiring;

/// The machines' routes, both for people (a session and
/// `admin:ManageMachines`) and for machines: the install routes, joining
/// with a token, limited by the login's limit, and renewing with a
/// certificate.
pub(crate) fn routes(
    machines: MachinesService,
    sessions: SessionService,
    provider: Option<AuthorizationServer>,
    auth: &AuthConfig,
) -> Result<axum::Router, Box<dyn std::error::Error>> {
    let join_rate_limit = auth.login_rate_limit;
    let certificates = client_certificates_from_env()?;
    // The lake console's credentials stand while their person does.
    let people = provider.map(|p| api::machines::lake::LakePeople::new(p, sessions.clone()));
    Ok(api::machines::routes(machines.clone(), sessions)
        .merge(api::machines::install::routes(machines.clone()))
        .merge(api::machines::join::routes(
            machines.clone(),
            join_rate_limit,
        ))
        // An expired machine's recovery (decision 0099), limited as the join.
        .merge(api::machines::recover::routes(
            machines.clone(),
            join_rate_limit,
        ))
        .merge(api::machines::renew::routes(
            machines.clone(),
            certificates.clone(),
        ))
        .merge(api::machines::alerts::routes(
            machines.clone(),
            certificates.clone(),
            crate::metrics_wiring::unknown_alerts(),
        ))
        .merge(api::machines::lake::routes(machines, certificates, people)))
}

/// The machines' use cases over PostgreSQL, with the installation's CA if
/// it has one, the replication of the warehouse, and the
/// lakes' root keys and admin keys sealed with the settings' key (`sealer`,
/// 0066 step 11).
pub(crate) fn service(
    pool: &PgPool,
    sealer: SecretBox,
) -> Result<MachinesService, Box<dyn std::error::Error>> {
    let machines = base(pool).with_recover_grace(recover_grace(
        env_value("QD_RECOVER_GRACE_DAYS").as_deref(),
    )?);
    let ca = Ca::from_env()?;
    let node = node_binary();
    let mut files = EmbeddedInstallFiles::new(ca.as_ref().map(Ca::cert_pem))?;
    if let Some(node) = &node {
        files = files.with_node_sha256(&node.sha256);
    }
    let lake = lake_files();
    if let Some(sums) = lake.kit.get(application::LAKE_KIT_SUMS) {
        files = files.with_lake_kit_sha256(&sums.sha256);
    }
    let internal = std::env::var("INTERNAL_DOMAIN").ok();
    let moves: Arc<dyn auth_gateway::LakeMoves> =
        Arc::new(infrastructure::PgLakeMoves::new(pool.clone()));
    let machines = machines
        .with_install(Arc::new(files), &public_url_from_env())
        // The node agent join.sh installs, and the internal entry point the
        // joined machines use (R3 of 2026-11-29).
        .with_join_agent(internal.as_deref(), node)
        // The master's address: join.sh writes its names that do not
        // resolve on the joining machine (manual install of 2026-12-15).
        .with_master_address(std::env::var("QD_CORE_ADDRESS").ok().as_deref())
        // The lake's disk under DRBD (core decision 0109): its tool and kit
        // for join.sh, its nodes kept here.
        .with_lake_files(lake)
        .with_lake_drbd(Arc::new(infrastructure::PgLakeDrbd::new(pool.clone())))
        .with_lake_keys(Arc::new(PgLakeRootKeys::new(pool.clone(), sealer.clone())))
        .with_pool_plans(Arc::new(PgPoolPlans::new(pool.clone())))
        // The lake's data buckets (quality decision 0114, amendment of
        // 2026-12-22).
        .with_data_buckets(Arc::new(infrastructure::PgLakeDataBuckets::new(
            pool.clone(),
        )))
        // Those marked for layers, each with its query-engine key (quality
        // decision 0114, layers per bucket).
        .with_layers(Arc::new(infrastructure::PgLakeLayers::new(
            pool.clone(),
            sealer.clone(),
        )))
        // The lake's move into pools (core decision 0110).
        .with_lake_moves(moves.clone())
        // Grafana's alerts about the machines (0072, point 11).
        .with_machine_alerts(Arc::new(PgMachineAlerts::new(pool.clone())));
    let machines = with_series(machines, pool);
    // Each lake's adapter (decision 0078): the main lake's at
    // `LAKE_ADMIN_URL` or, with it empty, on its approved machine (decision
    // 0091, point 4, as amended), a replica's on its machine; the client sends the
    // replica's root keys to replicate, presenting the application VM's
    // certificate (`LAKE_ADMIN_CERT_FILE` or `LAKE_CLIENT_CERT_FILE`) and
    // trusting the installation's CA (`LAKE_ADMIN_CA_FILE` or `CA_CERT_FILE`).
    let keys = Arc::new(PgLakeRootKeys::new(pool.clone(), sealer));
    let registry = Arc::new(PgMachines::new(pool.clone()));
    let drbd: Arc<dyn auth_gateway::LakeDrbdStore> =
        Arc::new(infrastructure::PgLakeDrbd::new(pool.clone()));
    let admins = AdapterLakeAdmins::from_env(keys).map(|a| {
        a.finding_main_lake_in(registry)
            .following_drbd(drbd.clone())
            .following_moves(moves.clone())
    });
    let machines = match admins {
        Ok(api) => {
            tokio::spawn(about_the_main_lake(api.clone()));
            let machines = machines
                .with_lake_admin(Arc::new(api))
                // The main lake, where the application reaches it (0066 step 11);
                // empty, its approved machine's gate.
                .with_main_lake(std::env::var("LAKE_ENDPOINT").ok());
            let machines = replication_wiring::with_replication(machines, pool);
            replication_wiring::spawn_reconcile(machines.clone());
            tokio::spawn(drive_lake_move(machines.clone()));
            tokio::spawn(sts_issuer_user(machines.clone()));
            machines
        }
        Err(e) => {
            tracing::warn!(error = %e, "the lakes' adapters are not reachable from here");
            machines
        }
    };
    Ok(match ca {
        Some(ca) => {
            tracing::info!("machines can join: the installation's CA is loaded");
            machines.with_signer(Arc::new(ca))
        }
        None => {
            tracing::warn!("no CA (CA_CERT_FILE, CA_KEY_FILE): machines cannot join");
            machines
        }
    })
}

/// The lake's move into pools, a step every [`MOVE_STEP_EVERY`] while one
/// is under way (core decision 0110); nothing is asked of the lake
/// otherwise.
async fn drive_lake_move(machines: MachinesService) {
    loop {
        if let Err(e) = machines.drive_lake_move().await {
            tracing::warn!(error = %e, "the lake's move: its step not taken");
        }
        tokio::time::sleep(MOVE_STEP_EVERY).await;
    }
}

/// How often the lake's move takes a step.
const MOVE_STEP_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// What the main lake's adapter says it is, logged once at start (decision
/// 0078, step 13): whether it serves `lake-admin/1`, or why it did not
/// answer. Settings → Lake asks its health.
async fn about_the_main_lake(admins: AdapterLakeAdmins) {
    use contracts::lake_admin::PROTOCOL;
    match admins.main_about().await {
        Ok(about) if about.protocols.iter().any(|p| p == PROTOCOL) => tracing::info!(
            implementation = %about.implementation,
            version = %about.version,
            "the main lake's adapter serves {PROTOCOL}"
        ),
        Ok(about) => tracing::warn!(
            protocols = ?about.protocols,
            "the main lake's adapter does not serve {PROTOCOL}"
        ),
        Err(e) => tracing::warn!(error = %e, "the main lake's adapter did not answer"),
    }
}

/// The STS issuer's lake user, made with the keys the package gives
/// (`RUSTFS_STS_ISSUER_*`) once the API starts (decision 0091, ruling 51);
/// asking again changes nothing. No key is logged.
async fn sts_issuer_user(machines: MachinesService) {
    use application::lake::{LakeCredentialKind, LakeKeys};
    let (access_key, secret_key) = match infrastructure::rustfs_sts::issuer_keys_from_env() {
        Ok(Some(keys)) => keys,
        Ok(None) => return,
        Err(e) => {
            tracing::warn!(error = %e, "the STS issuer's keys cannot be read");
            return;
        }
    };
    let keys = LakeKeys {
        access_key,
        secret_key,
    };
    // The lake may start after the API: tried again each minute for an hour
    // while the lake may answer later.
    for _ in 0..60 {
        match machines
            .ensure_lake_user(LakeCredentialKind::StsIssuer, &keys)
            .await
        {
            Ok(()) => {
                tracing::info!("the STS issuer's lake user is in place");
                // Its ceiling reads the data buckets: told now (making the
                // user put the canned policy back) and every hour.
                loop {
                    machines.tell_data_buckets().await;
                    tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                }
            }
            Err(e) if e.retryable() => {
                tracing::warn!(error = %e, "the STS issuer's lake user: the lake did not answer");
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            }
            Err(e) => {
                return tracing::warn!(error = %e, "the STS issuer's lake user could not be made");
            }
        }
    }
}

/// The machines' charts read from Mimir where the module that provides
/// `metrics` says (quality-sdk decision 0019 point 6; decision 0093),
/// presenting the application VM's certificate as the lake's client does.
/// None installed: the charts say "metrics not available".
fn with_series(machines: MachinesService, pool: &PgPool) -> MachinesService {
    let internal = std::env::var("INTERNAL_DOMAIN").unwrap_or_default();
    match LakeClient::from_env(MIMIR_TIMEOUT) {
        Ok(http) if !internal.trim().is_empty() => {
            let store = crate::updates_wiring::Store(PgMaintenanceStore::new(pool.clone()));
            let updates = application::UpdatesService::new(Arc::new(store));
            let location = Arc::new((updates, internal.trim().to_string()));
            let series = ProvidedSeries::new(location, http);
            machines.with_machine_series(Arc::new(series))
        }
        Ok(_) => machines,
        Err(e) => {
            tracing::warn!(error = %e, "the machines' charts cannot present a certificate");
            machines
        }
    }
}

fn base(pool: &PgPool) -> MachinesService {
    MachinesService::new(
        Arc::new(PgMachines::new(pool.clone())),
        Arc::new(RingJoinTokenMint::new()),
        Arc::new(PgAuditRepository::new(pool.clone())),
        Arc::new(SystemClock),
    )
    .with_sessions(Arc::new(PgMachineSessions::new(pool.clone())))
}

/// Whether the client certificate header is read, by
/// `INTERNAL_CLIENT_CERT_HEADER`: for renewing and for the machines' tokens.
pub(crate) fn client_certificates_from_env() -> Result<ClientCertificates, String> {
    client_certificates(env_value("INTERNAL_CLIENT_CERT_HEADER").as_deref())
}

/// `trusted`, or unset; anything else stops the start, rather than leave a
/// typo deciding whether a header is believed.
fn client_certificates(setting: Option<&str>) -> Result<ClientCertificates, String> {
    match setting {
        None => Ok(ClientCertificates::not_trusted()),
        Some("trusted") => {
            tracing::info!("the client certificate header of the internal entry point is trusted");
            Ok(ClientCertificates::trusting(Arc::new(
                X509CertificateReader,
            )))
        }
        Some(other) => Err(format!(
            "INTERNAL_CLIENT_CERT_HEADER is {other:?}: `trusted` or unset"
        )),
    }
}

/// `QD_RECOVER_GRACE_DAYS` (decision 0099): how many days after it expired
/// a machine's certificate may still recover, 1 to 90, 30 unset. Anything
/// else stops the start.
fn recover_grace(setting: Option<&str>) -> Result<std::time::Duration, String> {
    const DAY: u64 = 24 * 3600;
    let Some(raw) = setting else {
        return Ok(application::DEFAULT_RECOVER_GRACE);
    };
    let max = application::MAX_RECOVER_GRACE.as_secs() / DAY;
    match raw.trim().parse::<u64>() {
        Ok(days) if (1..=max).contains(&days) => Ok(std::time::Duration::from_secs(days * DAY)),
        _ => Err(format!(
            "QD_RECOVER_GRACE_DAYS is {raw:?}: a number of days from 1 to {max}"
        )),
    }
}

/// The node agent's binary the API serves to `join.sh`: `QD_NODE_BINARY`
/// (`/usr/local/bin/qd-node`, in the API's image); none when it cannot be
/// read, and then no join command is made.
fn node_binary() -> Option<application::NodeBinary> {
    let path = std::env::var("QD_NODE_BINARY").unwrap_or_else(|_| "/usr/local/bin/qd-node".into());
    match std::fs::read(&path) {
        Ok(bytes) => Some(application::NodeBinary {
            sha256: infrastructure::machines::sha256_hex(&bytes),
            bytes: Arc::new(bytes),
        }),
        Err(e) => {
            tracing::warn!(%path, "the node agent is not served, so no join command: {e}");
            None
        }
    }
}

/// The lake's DRBD tool (in this binary) and kit: the debs and their
/// `SHA256SUMS` in `QD_LAKE_KIT_DIR` (`/usr/share/qd/lake-kit`, put there
/// by the image), each checked against it; a kit that does not match is
/// not served (a lake machine then cannot join with DRBD).
fn lake_files() -> application::LakeFiles {
    let bin = |bytes: Vec<u8>| application::NodeBinary {
        sha256: infrastructure::machines::sha256_hex(&bytes),
        bytes: Arc::new(bytes),
    };
    let tool = Some(bin(infrastructure::machines::LAKE_TOOL.as_bytes().to_vec()));
    let dir = std::env::var("QD_LAKE_KIT_DIR").unwrap_or_else(|_| "/usr/share/qd/lake-kit".into());
    let dir = std::path::Path::new(&dir);
    let kit = match read_kit(dir) {
        Ok(kit) => {
            tracing::info!(files = kit.len(), "the lake's DRBD kit is served");
            kit.into_iter().map(|(n, b)| (n, bin(b))).collect()
        }
        Err(e) => {
            tracing::warn!(dir = %dir.display(), "the lake's DRBD kit is not served: {e}");
            Default::default()
        }
    };
    application::LakeFiles { tool, kit }
}

/// `SHA256SUMS` and every file it names, checked.
fn read_kit(dir: &std::path::Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let sums = std::fs::read(dir.join(application::LAKE_KIT_SUMS))
        .map_err(|e| format!("{}: {e}", application::LAKE_KIT_SUMS))?;
    let text = String::from_utf8(sums.clone()).map_err(|_| "SHA256SUMS is not text".to_string())?;
    let mut kit = vec![(application::LAKE_KIT_SUMS.to_string(), sums)];
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let (sha, name) = line
            .split_once(char::is_whitespace)
            .ok_or_else(|| format!("SHA256SUMS line {line:?}"))?;
        let name = name.trim().trim_start_matches('*');
        let plain = !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._+-~".contains(&b))
            && !name.starts_with('.');
        if !plain {
            return Err(format!("SHA256SUMS names {name:?}"));
        }
        let bytes = std::fs::read(dir.join(name)).map_err(|e| format!("{name}: {e}"))?;
        if infrastructure::machines::sha256_hex(&bytes) != sha.to_ascii_lowercase() {
            return Err(format!("{name} is not the one SHA256SUMS names"));
        }
        kit.push((name.to_string(), bytes));
    }
    Ok(kit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lake_kit_is_served_only_as_its_sums_say() {
        let dir = std::env::temp_dir().join(format!("qd-kit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a_1.0_amd64.deb"), b"deb").unwrap();
        let sha = infrastructure::machines::sha256_hex(b"deb");
        std::fs::write(dir.join("SHA256SUMS"), format!("{sha}  a_1.0_amd64.deb\n")).unwrap();
        let kit = read_kit(&dir).unwrap();
        assert_eq!(kit.len(), 2);
        std::fs::write(dir.join("a_1.0_amd64.deb"), b"other").unwrap();
        assert!(read_kit(&dir).is_err());
        std::fs::write(dir.join("SHA256SUMS"), format!("{sha}  ../x\n")).unwrap();
        assert!(read_kit(&dir).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_recovery_grace_is_one_to_ninety_days() {
        let day = std::time::Duration::from_secs(24 * 3600);
        assert_eq!(recover_grace(None), Ok(day * 30));
        assert_eq!(recover_grace(Some("7")), Ok(day * 7));
        assert_eq!(recover_grace(Some("90")), Ok(day * 90));
        for bad in ["0", "91", "-1", "30d", "many"] {
            assert!(recover_grace(Some(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_client_certificate_header_is_trusted_only_when_said() {
        assert!(!client_certificates(None).unwrap().is_trusted());
        assert!(client_certificates(Some("trusted")).unwrap().is_trusted());
        for other in ["true", "Trusted", "off", "yes"] {
            assert!(client_certificates(Some(other)).is_err(), "{other}");
        }
    }
}
