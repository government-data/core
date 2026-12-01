//! `server service-account --name NAME --policy POLICY... --token-file PATH
//! [--rotate] [--owner EMAIL]`: a service account for a machine of this
//! installation (the dev platform's demo, a script), made from the server
//! as `admin-access` is, so only who may run the server's commands makes
//! one. Its token is written to `PATH` with mode 0600 and printed nowhere.
//!
//! Running it again changes nothing that is in place: the account keeps
//! its token while `PATH` holds a valid one, and gets exactly the policies
//! named. A token that is lost, or `--rotate`, gets a new one; the old one
//! stops working at once. The account belongs to `--owner`, or to the
//! first administrator, and can do only what both its policies and its
//! owner allow.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use infrastructure::service_account_setup::{set_service_account, Asked, Outcome};
use infrastructure::service_tokens::ServiceTokenMint;
use infrastructure::{PgConfig, PgPool};
use platform::TokenMint;

const USAGE: &str =
    "usage: server service-account --name NAME --policy POLICY [--policy POLICY]... \
                     --token-file PATH [--rotate] [--owner EMAIL]";

type Failure = Box<dyn std::error::Error>;

/// The command's arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Args {
    name: String,
    policies: Vec<String>,
    token_file: PathBuf,
    rotate: bool,
    owner: Option<String>,
}

fn parse(args: &[String]) -> Result<Args, &'static str> {
    let (mut name, mut policies, mut token_file) = (None, Vec::new(), None);
    let (mut rotate, mut owner) = (false, None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().cloned().ok_or(USAGE);
        match arg.as_str() {
            "--name" => name = Some(value()?),
            "--policy" => policies.push(value()?),
            "--token-file" => token_file = Some(PathBuf::from(value()?)),
            "--owner" => owner = Some(value()?),
            "--rotate" => rotate = true,
            _ => return Err(USAGE),
        }
    }
    let name = name
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty() && n.chars().count() <= 100)
        .ok_or(USAGE)?;
    if policies.is_empty() {
        // None would give it every permission its owner has.
        return Err(USAGE);
    }
    policies.sort();
    policies.dedup();
    Ok(Args {
        name,
        policies,
        token_file: token_file.ok_or(USAGE)?,
        rotate,
        owner,
    })
}

/// What the command prints: where the token is, never the token.
fn line(outcome: Outcome, name: &str, path: &Path) -> String {
    let what = match outcome {
        Outcome::Created => "created; its token is in",
        Outcome::Rotated => "has a new token in",
        Outcome::Kept => "kept its token in",
    };
    format!("service account {name} {what} {}", path.display())
}

pub(crate) async fn run() -> Result<(), Failure> {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let args = parse(&args)?;
    crate::init_tracing();
    let pool = infrastructure::connect(&PgConfig::from_env()?).await?;
    infrastructure::run_migrations(&pool).await?;
    let outcome = ensure(&pool, &args, &ServiceTokenMint).await?;
    tracing::warn!(
        name = args.name,
        ?outcome,
        "service account set from the server"
    );
    println!("{}", line(outcome, &args.name, &args.token_file));
    Ok(())
}

/// The account as asked, its token in the file when it is new.
async fn ensure(pool: &PgPool, args: &Args, mint: &dyn TokenMint) -> Result<Outcome, Failure> {
    let held = std::fs::read_to_string(&args.token_file).ok();
    let staged = staged_path(&args.token_file);
    let asked = Asked {
        name: &args.name,
        policies: &args.policies,
        owner: args.owner.as_deref(),
        rotate: args.rotate,
        held: held.as_deref(),
    };
    // Written beside the file first: the token is in place before the
    // database takes it, and the file is never seen half written.
    let set = set_service_account(pool, asked, mint, |token| write_private(&staged, token)).await;
    match set {
        Ok(Outcome::Kept) => Ok(Outcome::Kept),
        Ok(done) => {
            std::fs::rename(&staged, &args.token_file)?;
            Ok(done)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&staged);
            Err(e.to_string().into())
        }
    }
}

fn staged_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".new-{}", std::process::id()));
    path.with_file_name(name)
}

/// `text` in a new file only its owner may read or write (0600).
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let _ = std::fs::remove_file(path);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()
}

#[cfg(test)]
#[path = "service_account_tests.rs"]
mod tests;
