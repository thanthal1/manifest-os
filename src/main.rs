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
use manifest_os::live;
use manifest_os::plan::{Account, InstallPlan};
use std::path::{Path, PathBuf};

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
        /// The manifest: a local path, one on GitHub (`github.com/you/setup`), a
        /// web address, or a bundled name.
        #[arg(conflicts_with = "plan")]
        file: Option<String>,
        /// An install plan as JSON, instead of the manifest and the flags below.
        #[arg(long, alias = "config", conflicts_with_all = ["disk", "base", "user", "password", "hostname", "answers"])]
        plan: Option<PathBuf>,
        /// Write progress events, one JSON object per line, to this file or
        /// pipe (e.g. /dev/fd/3). The log on stdout is unchanged.
        #[arg(long, value_name = "PATH")]
        events: Option<PathBuf>,
        /// Have the installed system follow it there: say when it changes, or with
        /// `=auto` apply that too. Not with --plan, which has a field for it.
        #[arg(long, value_name = "UPDATES", num_args = 0..=1, require_equals = true, default_missing_value = "ask", conflicts_with = "plan")]
        follow: Option<manifest::follow::Updates>,
        /// The disk to erase, e.g. /dev/sda.
        #[arg(long)]
        disk: Option<String>,
        /// The distro to build the system on (debian, ubuntu, fedora, opensuse or
        /// arch), for a manifest that doesn't say. Its packages get that one's names.
        #[arg(long)]
        base: Option<String>,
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
    /// Whether this machine is online, and its Wi-Fi device if it has one.
    /// Live system only: nothing here touches an installed system.
    Network {
        /// Print JSON, for front-ends (docs/front-ends.md).
        #[arg(long)]
        json: bool,
    },
    /// The disks this machine could be installed to, and what's on them.
    /// The disk the live system runs from isn't listed.
    Disks {
        /// Print JSON, for front-ends (docs/front-ends.md).
        #[arg(long)]
        json: bool,
    },
    /// Wi-Fi on the live system, through iwd.
    Wifi {
        #[command(subcommand)]
        action: WifiAction,
    },
    /// Print the base system's packages, one per line. iso/build.sh puts them
    /// (with their dependencies) on the ISO, so installs don't download them.
    #[command(hide = true)]
    IsoPackages,
}

#[derive(Subcommand)]
enum WifiAction {
    /// Scan, and list the networks in range, strongest first.
    Scan {
        /// Print JSON, for front-ends.
        #[arg(long)]
        json: bool,
    },
    /// Join a network. A password is read from standard input (one line), so
    /// it never shows up in the process list: `printf '%s\n' "$pw" | manifest-os
    /// wifi connect Home --passphrase-stdin`.
    Connect {
        ssid: String,
        #[arg(long)]
        passphrase_stdin: bool,
        /// Print JSON, for front-ends.
        #[arg(long)]
        json: bool,
    },
}

fn main() {
    if let Err(e) = run() {
        let message = format!("{e:#}");
        events::emit(&events::Event::Failed { message: &message });
        eprintln!("\nerror: {message}");
        // While the log is kept, output reaches the screen through a thread.
        manifest_os::log::settle();
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    match Cli::parse().command {
        Command::Network { json } => {
            let status = live::network_status();
            if json {
                println!("{}", serde_json::to_string(&status)?);
            } else {
                println!("online: {}", if status.online { "yes" } else { "no" });
                match &status.wifi {
                    Some(w) if w.hard_blocked => println!("wifi: {} (turned off by a switch or key)", w.name),
                    Some(w) => println!("wifi: {}", w.name),
                    None => println!("wifi: none"),
                }
            }
            Ok(())
        }
        Command::Disks { json } => {
            let disks = live::disks()?;
            if json {
                println!("{}", serde_json::to_string(&disks)?);
            } else if disks.is_empty() {
                println!("no disks to install to");
            } else {
                for d in &disks {
                    println!("{}  {}", d.path, d.title());
                    if !d.systems.is_empty() {
                        println!("    has {}", d.systems.join(", "));
                    }
                    for p in &d.partitions {
                        let fs = if p.fstype.is_empty() { String::new() } else { format!(", {}", p.fstype) };
                        println!("    {}  {} ({}{fs})", p.path, p.label, live::human_size(p.size_bytes));
                    }
                    if let Some(problem) = &d.problem {
                        println!("    can't be installed to: {problem}");
                    }
                    for r in &d.room {
                        let most = live::human_size(r.most_bytes);
                        match &r.shrink {
                            Some(p) => println!("    room beside {}: up to {most}, by making {p} smaller", r.holds),
                            None => println!("    room beside what's there: {most} free"),
                        }
                    }
                    if let Some(why) = &d.no_room {
                        println!("    no room beside what's there: {why}");
                    }
                }
            }
            Ok(())
        }
        Command::Wifi { action } => {
            let dev = live::wifi_device().context("this machine has no Wi-Fi device")?;
            match action {
                WifiAction::Scan { json } => {
                    let nets = live::wifi_scan(&dev)?;
                    if json {
                        println!("{}", serde_json::to_string(&nets)?);
                    } else {
                        for n in &nets {
                            let mark = if n.connected { "*" } else { " " };
                            println!("{mark} {:<32} {:>4} dBm  {}", n.ssid, n.signal_dbm, n.security);
                        }
                    }
                }
                WifiAction::Connect { ssid, passphrase_stdin, json } => {
                    let pass = if passphrase_stdin {
                        let mut line = String::new();
                        std::io::stdin().read_line(&mut line).context("reading the password")?;
                        Some(line.trim_end_matches(['\n', '\r']).to_string())
                    } else {
                        None
                    };
                    let online = live::wifi_connect(&dev, &ssid, pass.as_deref())?;
                    if json {
                        println!("{}", serde_json::json!({ "connected": true, "online": online }));
                    } else if online {
                        println!("joined {ssid}; online");
                    } else {
                        println!("joined {ssid}, but there's no internet yet");
                    }
                }
            }
            Ok(())
        }
        Command::IsoPackages => {
            for p in installer::BASE_PACKAGES.iter().chain(&manifest_os::storage::ALL_PACKAGES) {
                println!("{p}");
            }
            Ok(())
        }
        Command::Provision {
            follow, file, plan, events: events_path, disk, base, user, password, hostname, answers, dry_run, no_reboot } => {
            if let Some(path) = &events_path {
                events::open(path).with_context(|| format!("opening the events file {}", path.display()))?;
            }
            if !dry_run {
                manifest_os::log::start(Path::new(manifest_os::log::LOG))?;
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
                        (Some(username), Some(password)) => Some(Account { username, password, full_name: None }),
                        (None, None) => None,
                        _ => bail!("--user and --password go together"),
                    };
                    InstallPlan {
                        follow: follow.map(|u| manifest::follow::Follow::at(&manifest, u)).transpose()?,
                        disk,
                        alongside: None,
                        storage: Default::default(),
                        manifest,
                        base: base.map(|b| serde_json::from_value(b.into())).transpose()?,
                        account,
                        hostname,
                        answers: match answers {
                            Some(p) => read_answers(&p)?,
                            None => Default::default(),
                        },
                        secure_boot: None,
                        mirror: None,
                        keep_wifi: None,
                    }
                }
            };
            installer::execute(&plan, &Ctx::new(dry_run))?;
            let reboot = !dry_run && !no_reboot;
            manifest_os::log::settle();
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
