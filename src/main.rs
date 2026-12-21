//! `manifest-os`: the installer's command line.
//!
//! The rewrite starts with one front-end, `provision`: an unattended install
//! that is easy to test in a VM. The guided TUI and the GTK installer come back
//! once the core is stable.

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use manifest::exec::Ctx;
use manifest_os::installer;
use manifest_os::plan::{Account, InstallPlan};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "manifest-os",
    version,
    about = "Install Manifest OS: build a whole system from a manifest.",
    long_about = "Erase a disk, bootstrap a base system, apply a manifest to it, and convert it to Bedrock Linux."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Unattended install to a whole disk. ERASES the disk. Either give a
    /// manifest and --disk, or a single `--config plan.json` (an InstallPlan
    /// as JSON).
    Provision {
        /// The manifest: a local path, an http(s) URL, or a bundled name.
        file: Option<String>,
        /// An InstallPlan as JSON, instead of the flags below.
        #[arg(long)]
        config: Option<PathBuf>,
        /// The disk to erase, e.g. /dev/sda.
        #[arg(long)]
        disk: Option<String>,
        /// Your account's username (with --password). Becomes the manifest's
        /// primary user, with sudo.
        #[arg(long)]
        user: Option<String>,
        /// Password for --user.
        #[arg(long)]
        password: Option<String>,
        /// Override the manifest's hostname.
        #[arg(long)]
        hostname: Option<String>,
        /// A JSON object of answers to the manifest's survey questions.
        #[arg(long)]
        answers: Option<PathBuf>,
        /// Print every step without touching the disk.
        #[arg(long)]
        dry_run: bool,
        /// Don't reboot when done (so a test harness can inspect the result).
        #[arg(long)]
        no_reboot: bool,
    },
}

fn main() {
    if let Err(e) = run() {
        eprintln!("\nerror: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    match Cli::parse().command {
        Command::Provision { file, config, disk, user, password, hostname, answers, dry_run, no_reboot } => {
            let plan = match config {
                Some(path) => {
                    let raw = std::fs::read_to_string(&path)
                        .with_context(|| format!("reading {}", path.display()))?;
                    serde_json::from_str(&raw).with_context(|| format!("parsing {}", path.display()))?
                }
                None => {
                    let Some(manifest) = file else {
                        bail!("give a manifest, or --config <plan.json>");
                    };
                    let Some(disk) = disk else {
                        bail!("--disk is required (unless using --config)");
                    };
                    let account = match (user, password) {
                        (Some(username), Some(password)) => Some(Account { username, password }),
                        (None, None) => None,
                        _ => bail!("--user and --password go together"),
                    };
                    InstallPlan {
                        disk,
                        manifest,
                        account,
                        hostname,
                        answers: match answers {
                            Some(p) => read_answers(&p)?,
                            None => Vec::new(),
                        },
                    }
                }
            };
            installer::execute(&plan, &Ctx::new(dry_run))?;
            if !dry_run && !no_reboot {
                installer::reboot();
            }
            Ok(())
        }
    }
}

/// `{"id": value, …}` → answer pairs. Non-string values are passed as JSON text.
fn read_answers(path: &PathBuf) -> Result<Vec<(String, String)>> {
    let raw = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let v: serde_json::Value = serde_json::from_str(&raw).with_context(|| format!("parsing {}", path.display()))?;
    let Some(obj) = v.as_object() else {
        bail!("{} must be a JSON object of answers", path.display());
    };
    Ok(obj
        .iter()
        .map(|(k, val)| (k.clone(), val.as_str().map(str::to_string).unwrap_or_else(|| val.to_string())))
        .collect())
}
