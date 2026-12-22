//! `manifest-os`: the installer's command line.
//!
//! The rewrite starts with one front-end, `provision`: an unattended install
//! that is easy to test in a VM. The guided TUI and the GTK installer come back
//! once the core is stable.

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use manifest::exec::Ctx;
use manifest_os::events;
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
    /// manifest and --disk, or a single `--plan plan.json`: what every
    /// front-end does. The contract is in docs/front-ends.md.
    Provision {
        /// The manifest: a local path, an http(s) URL, or a bundled name.
        #[arg(conflicts_with = "plan")]
        file: Option<String>,
        /// An install plan as JSON, instead of the manifest and the flags below.
        #[arg(long, alias = "config", conflicts_with_all = ["disk", "user", "password", "hostname", "answers"])]
        plan: Option<PathBuf>,
        /// Write progress events, one JSON object per line, to this file or
        /// pipe (e.g. /dev/fd/3). The log on stdout is unchanged.
        #[arg(long, value_name = "PATH")]
        events: Option<PathBuf>,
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
    /// Print the base system's packages, one per line. iso/build.sh puts them
    /// (with their dependencies) on the ISO, so installs don't download them.
    #[command(hide = true)]
    IsoPackages,
}

fn main() {
    if let Err(e) = run() {
        let message = format!("{e:#}");
        events::emit(&events::Event::Failed { message: &message });
        eprintln!("\nerror: {message}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    match Cli::parse().command {
        Command::IsoPackages => {
            for p in installer::BASE_PACKAGES {
                println!("{p}");
            }
            Ok(())
        }
        Command::Provision { file, plan, events: events_path, disk, user, password, hostname, answers, dry_run, no_reboot } => {
            if let Some(path) = &events_path {
                events::open(path).with_context(|| format!("opening the events file {}", path.display()))?;
            }
            let plan = match plan {
                Some(path) => read_plan(&path)?,
                None => {
                    let Some(manifest) = file else {
                        bail!("give a manifest, or --plan <plan.json>");
                    };
                    let Some(disk) = disk else {
                        bail!("--disk is required (unless using --plan)");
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
                            None => Default::default(),
                        },
                    }
                }
            };
            installer::execute(&plan, &Ctx::new(dry_run))?;
            let reboot = !dry_run && !no_reboot;
            events::emit(&events::Event::Finished { reboot });
            if reboot {
                installer::reboot();
            }
            Ok(())
        }
    }
}

fn read_plan(path: &PathBuf) -> Result<InstallPlan> {
    let raw = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&raw).with_context(|| format!("{} isn't a valid install plan", path.display()))
}

/// A JSON object of survey answers, `{"id": value, …}`, keeping each value's
/// type.
fn read_answers(path: &PathBuf) -> Result<serde_json::Map<String, serde_json::Value>> {
    let raw = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    match serde_json::from_str(&raw).with_context(|| format!("parsing {}", path.display()))? {
        serde_json::Value::Object(map) => Ok(map),
        _ => bail!("{} must be a JSON object of answers", path.display()),
    }
}
