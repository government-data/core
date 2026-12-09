//! `qd-node` (decisions 0029, 0030, 0066): the agent every machine runs. It
//! joins once with its token, then keeps the machine's certificate renewed
//! with the certificate it has, writes the files its services read, and
//! runs a command once a new one is in place. No person is involved; the
//! key never leaves the machine. Files and their order: `store.rs`.
//!
//! Configuration, from the environment:
//!
//! - `QD_AGENT_DIR`: its directory (0700): `ca.crt`, `machine.pem`
//!   (certificate then key), `machine.key`, `machine.crt`, and `next.pem`
//!   while a renewal waits;
//! - `QD_INTERNAL_URL`: the API on Traefik's internal entry point,
//!   `https://<INTERNAL_DOMAIN>/api` (443), for renewing;
//! - `QD_RENEW_EVERY`: how often to renew (`8h`; `s`, `m`, `h`, `d`), ±10%;
//!   at start at once if under two thirds of the certificate is left;
//! - `QD_AFTER_RENEW`: a command run after a new certificate is in place
//!   (`pg_ctl reload`, `docker kill --signal HUP postgres`), without a
//!   shell: words split at whitespace, or a JSON array of strings;
//! - `QD_RENEW_MODE`: `rolling` (the default: a renewed certificate is
//!   taken at once) or `held` (taken only when `QD_HELD_READY` exits 0,
//!   asked every `QD_HELD_ASK_EVERY`, `5m`, once the one in use is older
//!   than `QD_HELD_AFTER`, `24h`: 0066, point 11).
//!
//! And to join, only while there is no `machine.pem`:
//!
//! - `QD_PUBLIC_URL`: the API on the public entry point, `https://<domain>/api`;
//!   kept after the join: an expired certificate is recovered there (core
//!   decision 0099), trusting `ca.crt` and `QD_CA_FILE` besides the public
//!   roots; without it an expired certificate stops the agent;
//! - `QD_MACHINE_NAME`: its certificate's `CN`;
//! - `QD_JOIN_TOKEN_FILE` (deleted once joined) or `QD_JOIN_TOKEN`;
//! - `QD_CA_SHA256`: the CA's fingerprint, as `server ca-init` prints it:
//!   an answer with another CA writes nothing and stops the agent;
//! - `QD_CA_FILE`: a CA to trust for the join's TLS besides the public
//!   roots (what `join.sh` checked against `--ca-sha256`). The renewal
//!   trusts `ca.crt` alone.
//!
//! With `QD_REGISTRY_PULL=on`, on a cluster's machine, it asks the API for
//! the registry token and its role's images (quality-sdk decision 0013)
//! once it has a certificate, then every 6 hours, 2 minutes after the API
//! held no token or a pull failed, and within a minute of the role's
//! revision changing (`GET /internal/machines/role-state`, asked every
//! minute: an update of the installation); after each round and every
//! minute it reports what it runs and how (`PUT …/role-state`); it puts each module's files under
//! `QD_AGENT_DIR/modules/<module>/`, logs in with a fresh 0700
//! configuration directory inside `QD_AGENT_DIR`, pulls each image by
//! digest, starts the role's services from the module's `compose.yml` and
//! removes the directory. The password is never logged. Each module gets its
//! own copy of the machine's certificate, `QD_AGENT_DIR/machine-copies/
//! <module>/`, owned by the uid its containers run as (the core hands it with
//! the role), brought up to the agent's own every minute (quality-sdk
//! decision 0013, ruling C1).
//!
//! With it too, every minute, it asks the core for the role backups it has
//! to dump (quality-sdk decision 0020): it checks free space, stops the
//! module's running services, dumps each volume to `QD_BACKUP_DIR`
//! (`QD_AGENT_DIR/backups` when unset), reads it back to its end marker,
//! starts the services again and reports; the newest checked dump per
//! module is kept. `qd-node restore <module> <id>`, run by a person, puts
//! one back.
//!
//! Its lines are every service's (decision 0026, `logging`): flat JSON with
//! `service` `node-agent` and `vm` from `OBS_VM`, filtered by `RUST_LOG`
//! (`info`), `LOG_FORMAT=pretty` for text. Its metrics (decision 0071:
//! renewals by result and the certificate's end) are served on
//! `QD_METRICS_ADDR` (decision 0102; unset, no port): `GET /metrics` over
//! mutual TLS, presenting the machine's own certificate from `QD_AGENT_DIR`
//! and asking a client certificate of its CA (`QD_METRICS_TLS_DIR` names
//! another directory, `off` plain HTTP for development only).
//!
//! It exits non-zero when a person must act: the token refused (401), the
//! name taken (409), the machine refused at renewing (retired or replaced:
//! remembered in `refused`, so a restart does not ask again), another CA,
//! or a certificate that ended. Anything else is tried again, backing off
//! up to 10 minutes. Nothing it logs holds a key, a token or a certificate.

use node_agent::agent::Agent;
use node_agent::config::Settings;
use node_agent::http::HttpApi;
use node_agent::metrics::NodeMetrics;
use node_agent::ports::{Processes, SystemClock};
use node_agent::registry::Pulled;
use node_agent::store::FileStore;

#[tokio::main]
async fn main() {
    logging::init(node_agent::SERVICE);
    let done = match std::env::args().nth(1).as_deref() {
        None => run().await,
        Some("restore") => restore().await,
        Some(other) => Err(format!("{other}: no such command").into()),
    };
    if let Err(e) = done {
        eprintln!("qd-node: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let settings = Settings::from(|name| std::env::var(name).ok())?;
    let store = FileStore::open(&settings.dir)
        .map_err(|e| format!("QD_AGENT_DIR {}: {e}", settings.dir.display()))?;
    let join_ca = match &settings.ca_file {
        Some(file) => {
            Some(std::fs::read(file).map_err(|e| format!("QD_CA_FILE {}: {e}", file.display()))?)
        }
        None => None,
    };
    if std::env::var("QD_REGISTRY_PULL").is_ok_and(|v| v == "on") {
        let store = FileStore::open(&settings.dir)
            .map_err(|e| format!("QD_AGENT_DIR {}: {e}", settings.dir.display()))?;
        let api = HttpApi::new("", &settings.internal_url, None);
        tokio::spawn(pull_images(store.clone(), api));
        let backups = backup_dir(&settings.dir);
        let api = HttpApi::new("", &settings.internal_url, None);
        tokio::spawn(role_backups(store.clone(), api, backups));
        tokio::spawn(sync_copies(store));
    }
    let public_url = settings.public_url.clone().unwrap_or_default();
    let drives = node_agent::role_files::Drives::from_env().map(|d| d.count);
    let api = HttpApi::new(&public_url, &settings.internal_url, join_ca).with_drives(drives);
    tracing::info!(mode = ?settings.mode, every = ?settings.renew_every, "qd-node started");
    let metrics = NodeMetrics::start(store.clone());
    let agent =
        Agent::new(settings, store, api, SystemClock, Processes::default()).with_renewals(metrics);
    Err(agent.run().await.into())
}

/// The role's images, pulled with the registry token, for as long as the
/// agent runs: at once when the core's revision of the role changes (asked
/// every minute), else every 6 hours; what runs reported every minute.
async fn pull_images(store: FileStore, api: HttpApi) {
    let docker = node_agent::registry::DockerCli::default();
    let mut follower = node_agent::rollout::Follower::new();
    let modules = store.path("modules");
    let mut last_round = std::time::Instant::now();
    loop {
        let since = last_round.elapsed();
        let pulled = follower
            .minute(&store, &api, &docker, &modules, since)
            .await;
        if let Some(pulled) = &pulled {
            last_round = std::time::Instant::now();
            match pulled {
                // Said by the round's own line, with its duration.
                Pulled::All(_) | Pulled::Retry(_) => {}
                Pulled::NotForRole => {
                    tracing::info!("no installed module declares this machine's role")
                }
                Pulled::NoCertificate(why) => {
                    tracing::debug!("the role's images, once the certificate is in place: {why}")
                }
                Pulled::Pending => {
                    tracing::info!("the machine waits for approval: the role's images then")
                }
            }
            if let Pulled::NoCertificate(_) = pulled {
                tokio::time::sleep(pulled.next_in()).await;
                continue;
            }
        }
        tokio::time::sleep(node_agent::rollout::LOOK_EVERY).await;
    }
}

/// Where role backups go: `QD_BACKUP_DIR` (a second disk, named at join),
/// else `<QD_AGENT_DIR>/backups`.
fn backup_dir(agent_dir: &std::path::Path) -> std::path::PathBuf {
    match std::env::var("QD_BACKUP_DIR") {
        Ok(dir) if !dir.trim().is_empty() => dir.trim().into(),
        _ => agent_dir.join("backups"),
    }
}

/// The role backups the core asks for, every minute (quality-sdk decision
/// 0020), for as long as the agent runs.
async fn role_backups(store: FileStore, api: HttpApi, root: std::path::PathBuf) {
    use node_agent::role_backup::{docker, poll};
    let project = docker::ComposeProject::new(store.path("modules"));
    loop {
        match poll::round(&store, &api, &project, &docker::HostDisk, &root).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(reported = n, "role backups reported"),
            Err(e) => tracing::debug!("role backups, again in a minute: {e}"),
        }
        tokio::time::sleep(poll::ASK_EVERY).await;
    }
}

/// `qd-node restore <module> <id>`: a person puts a checked role backup
/// back (quality-sdk decision 0020, point 8).
async fn restore() -> Result<(), Box<dyn std::error::Error>> {
    use node_agent::role_backup::{docker, restore};
    let args: Vec<String> = std::env::args().skip(2).collect();
    let [module, id] = args.as_slice() else {
        return Err("usage: qd-node restore <module> <backup id>".into());
    };
    let dir = std::env::var("QD_AGENT_DIR").map_err(|_| "QD_AGENT_DIR is not set")?;
    let dir = std::path::PathBuf::from(dir);
    let project = docker::ComposeProject::new(dir.join("modules"));
    let n = restore::restore(&project, &backup_dir(&dir), module, id).await?;
    println!("{module}: {n} volume(s) restored from {id}");
    Ok(())
}

/// Each role module's copy of the machine's certificate brought up to the
/// agent's own every minute, so a renewal reaches the modules' containers
/// (quality-sdk decision 0013, ruling C1).
async fn sync_copies(store: FileStore) {
    let root = store.path(node_agent::machine_copies::DIR);
    loop {
        let (written, failed) = node_agent::machine_copies::sync(store.dir(), &root);
        for module in written {
            tracing::info!(%module, "the machine's certificate was copied again");
        }
        for (module, why) in failed {
            tracing::warn!(%module, "its copy of the machine's certificate is not up to date: {why}");
        }
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}
