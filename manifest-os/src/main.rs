//! `manifest-os` — the installer's command line.
//!
//! Builds a whole system from a manifest: partition, format, bootstrap a base,
//! then hand the new root to the `manifest` engine (`manifest install` inside
//! the chroot). `tui` is the guided text installer; `provision` is the same
//! flow headless, for automation and CI. The GTK front-end is `manifest-gui`.

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use manifest::exec::Ctx;
use manifest_os::probe::{Account, ExtraUser, InstallPlan, StaticIp};
use manifest_os::{installer, tui};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "manifest-os",
    version,
    about = "Install Manifest OS: build a whole system from a manifest.",
    long_about = "Partition a disk, bootstrap a base system, and apply a manifest to it."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
// One instance, parsed once at startup — the size gap between `Provision` and
// `Tui` doesn't matter, and boxing would clutter the flag structs.
#[allow(clippy::large_enum_variant)]
enum Command {
    /// Launch the guided installer TUI (the friendly first-boot experience).
    Tui {
        /// Preview the install steps without touching the disk.
        #[arg(long)]
        dry_run: bool,
    },
    /// Unattended full install to a disk (the TUI/GUI flow, headless). Drives
    /// the same `installer::execute`, so it's scriptable for automation + CI.
    /// Either give `file` + flags, or skip the wizard entirely with a single
    /// `--config preseed.json` (an InstallPlan as JSON — see the GUI's Review
    /// page "equivalent command" or any of the flags below for its shape).
    Provision {
        /// Path to a manifest.json. Omit if using --config.
        file: Option<PathBuf>,
        /// A preseed file: an InstallPlan as JSON, bypassing every flag below.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Target disk, e.g. /dev/sda.
        #[arg(long)]
        disk: Option<String>,
        /// "erase" (wipe the disk) or "alongside" (dual-boot an existing OS).
        #[arg(long, default_value = "erase")]
        mode: String,
        /// Root filesystem: "ext4", "btrfs", or "xfs".
        #[arg(long, default_value = "ext4")]
        filesystem: String,
        /// Swap: "zram", "none", "swapfile", or "partition".
        #[arg(long, default_value = "zram")]
        swap: String,
        /// Swap size in GiB (swapfile/partition).
        #[arg(long)]
        swap_size_gib: Option<u32>,
        /// GiB to give Manifest OS when mode=alongside.
        #[arg(long)]
        alongside_gib: Option<u32>,
        /// Create this admin account (with --password).
        #[arg(long)]
        user: Option<String>,
        /// Password for --user.
        #[arg(long)]
        password: Option<String>,
        /// Additional account, repeatable: "name:password" or
        /// "name:password:sudo".
        #[arg(long = "extra-user")]
        extra_user: Vec<String>,
        /// Override the hostname.
        #[arg(long)]
        hostname: Option<String>,
        /// "none" (default), "full" (LUKS2 the whole root), or "home" (LUKS2 a
        /// separate /home only). "full"/"home" need --passphrase; erase-install
        /// only.
        #[arg(long, default_value = "none")]
        encrypt_mode: String,
        /// LUKS passphrase for --encrypt-mode full|home.
        #[arg(long)]
        passphrase: Option<String>,
        /// Root partition size in GiB when --encrypt-mode home (the rest of
        /// the disk becomes /home). Default 40.
        #[arg(long)]
        root_gib: Option<u32>,
        /// Put root on an LVM logical volume (composes with encryption/RAID).
        #[arg(long)]
        lvm: bool,
        /// Mirror root onto this second disk via mdadm RAID1.
        #[arg(long)]
        raid1_disk: Option<String>,
        /// Timezone (e.g. America/New_York), locale (e.g. en_US.UTF-8), keymap.
        #[arg(long)]
        timezone: Option<String>,
        #[arg(long)]
        locale: Option<String>,
        #[arg(long)]
        keymap: Option<String>,
        /// Set a root password (root is locked by default — login is via
        /// --user's wheel/sudo membership).
        #[arg(long)]
        root_password: Option<String>,
        /// Log the created (or manifest's primary) account in automatically.
        #[arg(long)]
        autologin: bool,
        /// Install the proprietary NVIDIA driver (nvidia-dkms).
        #[arg(long)]
        install_nvidia: bool,
        /// Install and enable CUPS printing.
        #[arg(long)]
        install_printing: bool,
        /// Don't install the System Snapshots desktop app (for headless/server
        /// installs with no GUI).
        #[arg(long)]
        no_desktop_app: bool,
        /// A local script to run inside the chroot after everything else.
        #[arg(long)]
        post_script: Option<String>,
        /// Static IPv4 for the install (CIDR, e.g. 192.168.1.50/24). Needs
        /// --gateway too. Omit for DHCP.
        #[arg(long)]
        static_ip: Option<String>,
        #[arg(long)]
        gateway: Option<String>,
        /// Comma-separated resolver IPs for --static-ip.
        #[arg(long)]
        dns: Option<String>,
        /// HTTP(S) proxy for the base install's own downloads, e.g.
        /// http://10.0.0.1:3128.
        #[arg(long)]
        proxy: Option<String>,
        /// Bring up a VLAN before installing: tag --vlan-id on --vlan-parent.
        #[arg(long)]
        vlan_id: Option<u16>,
        #[arg(long)]
        vlan_parent: Option<String>,
        /// JSON object of survey answers for the manifest's questions.
        #[arg(long)]
        answers: Option<PathBuf>,
        /// Preview every step without touching the disk.
        #[arg(long)]
        dry_run: bool,
        /// Don't reboot when done (so a harness can inspect the result).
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
        Command::Tui { dry_run } => match tui::run()? {
            Some(plan) => {
                installer::execute(&plan, &Ctx::new(dry_run))?;
                if !dry_run {
                    installer::finish_and_reboot();
                }
                Ok(())
            }
            None => {
                println!("Installer cancelled.");
                Ok(())
            }
        },
        Command::Provision {
            file,
            config,
            disk,
            mode,
            filesystem,
            swap,
            swap_size_gib,
            alongside_gib,
            user,
            password,
            extra_user,
            hostname,
            encrypt_mode,
            passphrase,
            root_gib,
            lvm,
            raid1_disk,
            timezone,
            locale,
            keymap,
            root_password,
            autologin,
            install_nvidia,
            install_printing,
            no_desktop_app,
            post_script,
            static_ip,
            gateway,
            dns,
            proxy,
            vlan_id,
            vlan_parent,
            answers,
            dry_run,
            no_reboot,
        } => {
            let plan = if let Some(config) = config {
                // Preseed: an InstallPlan as JSON, bypassing every other flag.
                let raw = std::fs::read_to_string(&config)?;
                serde_json::from_str(&raw)
                    .with_context(|| format!("parsing preseed config {}", config.display()))?
            } else {
                let Some(file) = file else {
                    anyhow::bail!("provide a manifest file, or --config <preseed.json>");
                };
                let Some(disk) = disk else {
                    anyhow::bail!("--disk is required (unless using --config)");
                };
                // Survey answers (optional JSON object {"id": value}).
                let answers_vec: Vec<(String, String)> = match &answers {
                    Some(p) => {
                        let raw = std::fs::read_to_string(p)?;
                        let v: serde_json::Value = serde_json::from_str(&raw)?;
                        v.as_object()
                            .map(|o| {
                                o.iter()
                                    .map(|(k, val)| {
                                        let s = val
                                            .as_str()
                                            .map(str::to_string)
                                            .unwrap_or_else(|| val.to_string());
                                        (k.clone(), s)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default()
                    }
                    None => Vec::new(),
                };
                let account = match (user, password) {
                    (Some(u), Some(pw)) => Some(Account {
                        full_name: u.clone(),
                        username: u,
                        password: pw,
                    }),
                    (None, None) => None,
                    // Don't silently finish an install missing its admin account.
                    _ => anyhow::bail!("--user and --password must be given together"),
                };
                // "name:password[:sudo]"
                let mut extra_users: Vec<ExtraUser> = Vec::new();
                for s in &extra_user {
                    let mut parts = s.splitn(3, ':');
                    match (parts.next(), parts.next()) {
                        (Some(username), Some(password)) if !username.is_empty() => {
                            extra_users.push(ExtraUser {
                                username: username.to_string(),
                                password: password.to_string(),
                                sudo: parts.next() == Some("sudo"),
                            });
                        }
                        _ => anyhow::bail!(
                            "bad --extra-user `{s}` (expected name:password or name:password:sudo)"
                        ),
                    }
                }
                let static_ip = match (static_ip, gateway) {
                    (Some(address), Some(gw)) => {
                        Some(StaticIp { address, gateway: gw, dns: dns.unwrap_or_default() })
                    }
                    (None, None) => None,
                    _ => anyhow::bail!("--static-ip and --gateway must be given together"),
                };
                InstallPlan {
                    disk,
                    install_mode: mode,
                    alongside_gib,
                    shrink_part: None,
                    filesystem,
                    swap,
                    swap_size_gib,
                    manifest: file.to_string_lossy().to_string(),
                    answers: answers_vec,
                    account,
                    extra_users,
                    hostname,
                    encrypt_mode,
                    encrypt_passphrase: passphrase.unwrap_or_default(),
                    root_gib,
                    lvm,
                    raid1_disk,
                    timezone,
                    locale,
                    keymap,
                    root_password,
                    autologin,
                    install_nvidia,
                    install_printing,
                    skip_desktop_app: no_desktop_app,
                    post_install_script: post_script,
                    static_ip,
                    proxy,
                    vlan_id,
                    vlan_parent,
                }
            };
            installer::execute(&plan, &Ctx::new(dry_run))?;
            if !dry_run && !no_reboot {
                installer::finish_and_reboot();
            }
            Ok(())
        }
    }
}
