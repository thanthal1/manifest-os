//! The installer: a disk and a manifest in, an installed Manifest OS out.
//!
//! It does only what a manifest can't:
//!
//! 1. **The live environment**: network, clock, mirrors, keyring.
//! 2. **The disk**: erase, partition, format, mount.
//! 3. **The base**: `pacstrap` a minimal Arch, `genfstab`.
//! 4. **The manifest**: stage it, write the person's choices into it as
//!    ordinary fields (bootloader, account, hostname), and run
//!    `manifest install` inside the new root.
//! 5. **Bedrock**: convert the finished root into Bedrock Linux
//!    ([`crate::bedrock`]).
//! 6. **The boot order**: make the firmware boot the new system.
//!
//! Anything about what the installed system *is* goes in step 4, as a manifest
//! field the engine applies. If the engine can't express something, the engine
//! changes. This file never grows a step that configures the installed system
//! by itself (see "Build philosophy" in README.md).
//!
//! This is the rewrite's skeleton: erase-disk installs only, ext4 root, GRUB.
//! Dual boot, LUKS, LVM, RAID and swap options come back one at a time.

use crate::bedrock;
use crate::events::{self, stage, step};
use crate::plan::InstallPlan;
use anyhow::{bail, Context, Result};
use manifest::exec::Ctx;
use std::path::Path;

/// Where the manifest is staged inside the new root, and the same path as the
/// engine sees it from inside the chroot.
const STAGED: &str = "/mnt/etc/manifest-install.json";
const STAGED_IN_ROOT: &str = "/etc/manifest-install.json";
const ANSWERS: &str = "/mnt/etc/manifest-answers.json";
const ANSWERS_IN_ROOT: &str = "/etc/manifest-answers.json";

/// Run a whole install. Destructive: erases `plan.disk`.
pub fn execute(plan: &InstallPlan, ctx: &Ctx) -> Result<()> {
    if plan.disk.trim().is_empty() {
        bail!("no target disk given");
    }
    let uefi = is_uefi();
    events::emit(&events::Event::Started {
        disk: &plan.disk,
        manifest: &plan.manifest,
        firmware: if uefi { "uefi" } else { "bios" },
        dry_run: ctx.dry_run,
        stages: &events::STAGES,
    });
    println!(
        "→ Installing Manifest OS to {} ({}){}",
        plan.disk,
        if uefi { "UEFI" } else { "BIOS" },
        if ctx.dry_run { "  [dry-run: nothing will be executed]" } else { "" }
    );
    let result = run(plan, uefi, ctx);
    save_install_log(ctx);
    result
}

fn run(plan: &InstallPlan, uefi: bool, ctx: &Ctx) -> Result<()> {
    // 1. The live environment. Everything that can fail without touching the
    //    disk is checked here, before the disk is erased.
    stage(1);
    ensure_online(ctx)?;
    fix_clock(ctx);
    rank_mirrors(ctx);
    ensure_keyring(ctx)?;
    precheck_manifest(&plan.manifest)?;
    bedrock::precheck(ctx)?;

    // 2. The disk.
    stage(2);
    free_disk(&plan.disk, ctx);
    let parts = partition(&plan.disk, uefi, ctx)?;
    format(&parts, ctx)?;
    mount(&parts, ctx)?;
    setup_install_zram(ctx)?;

    // 3. The base.
    stage(3);
    pacstrap(ctx)?;
    ctx.shell("genfstab -U /mnt >> /mnt/etc/fstab", true)?;

    // 4. The manifest.
    stage(4);
    create_bootstrap_user(ctx)?;
    stage_manifest(&plan.manifest, ctx)?;
    write_choices(plan, ctx)?;
    let answers = write_answers(plan, ctx)?;
    stage_binary(ctx)?;
    let applied = run_manifest(answers, ctx);
    remove_bootstrap_user(ctx);
    applied?;
    sanitize_persisted_manifest(ctx);

    // 5. Bedrock.
    stage(5);
    bedrock::hijack(ctx)?;

    // 6. The boot order.
    stage(6);
    finalize_boot(uefi, ctx);

    println!("\n✓ Manifest OS installed. The first boot finishes the Bedrock conversion.");
    Ok(())
}

// ---------------------------------------------------------------------------
// 1. The live environment
// ---------------------------------------------------------------------------

/// Whether the live system booted via UEFI (vs legacy BIOS).
pub fn is_uefi() -> bool {
    Path::new("/sys/firmware/efi").exists()
}

/// Whether Arch's servers are reachable over HTTPS, which is what the install
/// needs. Not `ping`: many networks drop ICMP while the web works, and a single
/// lost packet used to fail the whole install. One try; see [`wait_online`].
fn is_online() -> bool {
    let https = std::process::Command::new("curl")
        .args(["-fsS", "-o", "/dev/null", "--max-time", "5", "-I", "https://archlinux.org"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    https
        || std::process::Command::new("ping")
            .args(["-c", "1", "-W", "2", "archlinux.org"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
}

/// Waits up to `secs` for the network: right after boot, DHCP and DNS may
/// still be settling when the installer starts.
fn wait_online(secs: u64) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        if is_online() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}

/// The base system is downloaded during install, so fail early and clearly.
fn ensure_online(ctx: &Ctx) -> Result<()> {
    step("Checking internet connection");
    if ctx.dry_run {
        return Ok(());
    }
    if !wait_online(30) {
        bail!(
            "No internet connection. Connect to Wi-Fi or plug in an Ethernet cable, then try again: \
             the base system is downloaded during install."
        );
    }
    println!("  · online");
    Ok(())
}

/// Set the clock from an HTTPS `Date:` header. A machine with a dead CMOS
/// battery boots with a wrong date, and pacman then rejects every signature as
/// not yet valid. NTP stays off for the install: it can step the clock backward
/// between `pacman-key --init` and `--populate` and break the keyring.
/// Best-effort.
fn fix_clock(ctx: &Ctx) {
    if ctx.dry_run {
        return;
    }
    step("Setting the clock");
    let _ = ctx.shell(
        "timedatectl set-ntp false 2>/dev/null || true; \
         for url in https://archlinux.org https://www.cloudflare.com https://www.google.com; do \
            d=$(curl -sI --max-time 8 \"$url\" 2>/dev/null | grep -i '^date:' | head -n1 | cut -d' ' -f2-); \
            if [ -n \"$d\" ]; then date -s \"$d\" >/dev/null 2>&1 && break; fi; \
         done; \
         hwclock --systohc 2>/dev/null || true",
        true,
    );
    let _ = ctx.shell("printf '  · clock set to '; date -u '+%Y-%m-%d %H:%M:%S UTC'", true);
}

/// Point pacman at the Arch geo mirror plus speed-ranked backups, and use a
/// curl downloader that is patient with a slow mirror (pacman's own aborts at
/// <1 byte/s for 10 s, which killed real installs) but not with a dead one: a
/// transfer stalled for a minute is retried, resuming where it stopped, and
/// after five tries pacman moves on to the next mirror. Without the stall
/// limit one dead connection hung an install for over an hour. pacstrap
/// copies both into the new root. Best-effort.
fn rank_mirrors(ctx: &Ctx) {
    if ctx.dry_run {
        return;
    }
    step("Selecting fast package mirrors");
    let xfer = "XferCommand = /usr/bin/curl -fL -C - --retry 5 --retry-delay 2 --retry-connrefused --connect-timeout 30 --speed-limit 1 --speed-time 60 -o %o %u";
    let _ = ctx.shell(
        &format!(
            "printf 'Server = https://geo.mirror.pkgbuild.com/$repo/os/$arch\\n' > /etc/pacman.d/mirrorlist; \
             if command -v reflector >/dev/null 2>&1; then \
               timeout 45 reflector --protocol https --latest 15 --sort rate --download-timeout 4 \
                 2>/dev/null >> /etc/pacman.d/mirrorlist || true; \
             fi; \
             sed -i '/^[[:space:]]*XferCommand/d' /etc/pacman.conf; \
             sed -i '/^\\[options\\]/a {xfer}' /etc/pacman.conf; \
             echo '  · geo mirror + ranked backups; resilient curl downloader'"
        ),
        true,
    );
}

/// An empty live keyring makes pacstrap fail signature checks. Idempotent.
fn ensure_keyring(ctx: &Ctx) -> Result<()> {
    step("Preparing package keyring");
    ctx.sudo("pacman-key", &["--init"])?;
    ctx.sudo("pacman-key", &["--populate", "archlinux"])?;
    Ok(())
}

/// Resolve the manifest to a file on the ISO or disk. Anything that looks like
/// a path (it has a `/` or ends in `.json`) is a path, even if it's missing, so
/// the error names what was asked for. A bare name is a manifest bundled on
/// the ISO.
fn manifest_source(choice: &str) -> String {
    if choice.contains('/') || choice.ends_with(".json") || Path::new(choice).is_file() {
        choice.to_string()
    } else {
        format!("/usr/share/manifest-os/examples/{choice}.json")
    }
}

/// Make sure a local manifest is readable and valid before the disk is erased.
/// URL manifests are checked after download, in [`stage_manifest`].
/// Read-only, so a dry run checks it too: a front-end can dry-run a plan to
/// learn whether its manifest would be accepted.
fn precheck_manifest(choice: &str) -> Result<()> {
    if choice.starts_with("http://") || choice.starts_with("https://") {
        return Ok(());
    }
    let src = manifest_source(choice);
    let raw = std::fs::read_to_string(&src).with_context(|| format!("can't read the manifest at {src}"))?;
    if raw.trim().is_empty() {
        bail!("the manifest ({src}) is empty");
    }
    manifest::manifest::Manifest::from_str(&raw)
        .with_context(|| format!("the manifest ({src}) is not a valid manifest"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 2. The disk
// ---------------------------------------------------------------------------

/// The partitions the install uses.
struct Parts {
    esp: Option<String>,
    root: String,
}

/// Device path for partition `n` of `disk`: nvme/mmc devices need a `p`
/// separator (`/dev/nvme0n1p1`), plain `sdX` devices don't.
fn part_path(disk: &str, n: u32) -> String {
    let sep = if disk.chars().last().is_some_and(|c| c.is_ascii_digit()) { "p" } else { "" };
    format!("{disk}{sep}{n}")
}

/// Unmount anything still using the disk (a leftover `/mnt`, swap, automounted
/// partitions) so the kernel can re-read its partition table. Best-effort.
fn free_disk(disk: &str, ctx: &Ctx) {
    step("Releasing the disk");
    let _ = ctx.shell(
        &format!(
            "umount -R /mnt 2>/dev/null || true; \
             swapoff -a 2>/dev/null || true; \
             for p in $(lsblk -lnpo NAME {disk} 2>/dev/null | tail -n +2); do \
                swapoff \"$p\" 2>/dev/null || true; \
                umount -fR \"$p\" 2>/dev/null || true; \
             done; \
             udevadm settle 2>/dev/null || true"
        ),
        true,
    );
}

/// Erase the disk and lay out `[ESP (UEFI only)] root`. BIOS gets an MBR label
/// with the boot flag on root.
fn partition(disk: &str, uefi: bool, ctx: &Ctx) -> Result<Parts> {
    step("Partitioning");
    let layout = if uefi { "label: gpt\n,550M,U\n,,L\n" } else { "label: dos\n,,L,*\n" };
    ctx.shell(
        &format!(
            "set -e\n\
             wipefs -af {disk} >/dev/null 2>&1 || true\n\
             printf '{layout}' | sfdisk --force --wipe always {disk}\n\
             partprobe {disk} >/dev/null 2>&1 || true\n\
             udevadm settle >/dev/null 2>&1 || true"
        ),
        true,
    )?;
    Ok(if uefi {
        Parts { esp: Some(part_path(disk, 1)), root: part_path(disk, 2) }
    } else {
        Parts { esp: None, root: part_path(disk, 1) }
    })
}

/// ext4 root: Bedrock needs xattrs and file capabilities on root, and warns off
/// GRUB on btrfs, so ext4 is the one root filesystem for now.
fn format(parts: &Parts, ctx: &Ctx) -> Result<()> {
    step("Formatting");
    if let Some(esp) = &parts.esp {
        ctx.sudo("mkfs.fat", &["-F32", esp])?;
    }
    ctx.sudo("mkfs.ext4", &["-F", &parts.root])
}

fn mount(parts: &Parts, ctx: &Ctx) -> Result<()> {
    ctx.sudo("mount", &[&parts.root, "/mnt"])?;
    if let Some(esp) = &parts.esp {
        ctx.sudo("mkdir", &["-p", "/mnt/boot"])?;
        ctx.sudo("mount", &[esp, "/mnt/boot"])?;
    }
    Ok(())
}

/// Compressed RAM swap for the install itself, so low-memory machines survive
/// pacstrap and AUR builds. Live environment only: the installed system's swap
/// is the manifest's business.
fn setup_install_zram(ctx: &Ctx) -> Result<()> {
    step("Preparing low-memory install swap");
    ctx.shell(
        r#"
if swapon --show=NAME | grep -qx /dev/zram0; then echo "  · zram swap already active"; exit 0; fi
modprobe zram num_devices=1 2>/dev/null || modprobe zram 2>/dev/null || true
if [ ! -e /sys/block/zram0/disksize ]; then echo "  · no zram on this kernel; continuing without install swap"; exit 0; fi
mem_kb=$(awk '/MemTotal/ { print $2 }' /proc/meminfo)
size_mb=$((mem_kb / 1024 * 2))
[ "$size_mb" -lt 2048 ] && size_mb=2048
[ "$size_mb" -gt 8192 ] && size_mb=8192
swapoff /dev/zram0 2>/dev/null || true
echo 1 > /sys/block/zram0/reset 2>/dev/null || true
echo lz4 > /sys/block/zram0/comp_algorithm 2>/dev/null || true
echo "${size_mb}M" > /sys/block/zram0/disksize
mkswap /dev/zram0 >/dev/null
swapon -p 100 /dev/zram0
echo "  · enabled ${size_mb}M compressed zram swap"
"#,
        true,
    )
}

// ---------------------------------------------------------------------------
// 3. The base
// ---------------------------------------------------------------------------

/// A minimal Arch for the engine to run in. `mkinitcpio` is named so pacstrap
/// doesn't prompt between `initramfs` providers; `curl` backs the downloader
/// [`rank_mirrors`] configured, which pacstrap copies into the new root.
pub const BASE_PACKAGES: [&str; 6] = ["base", "linux", "linux-firmware", "mkinitcpio", "sudo", "curl"];

/// Where the live ISO keeps the package files of [`BASE_PACKAGES`] and their
/// dependencies (iso/build.sh puts them there). Only pacstrap reads them: the
/// engine's later installs run in the new root, which can't see the ISO. Read-only, and possibly older than the mirrors: pacman takes a
/// file from here only when it's exactly the version it wants.
pub const ISO_PACKAGE_CACHE: &str = "/usr/share/manifest-os/pkg";

fn pacstrap(ctx: &Ctx) -> Result<()> {
    step("Installing the base system (pacstrap)");
    let mut args = vec!["-K"];
    let conf = "/tmp/manifest-os-pacstrap.conf";
    let carried = std::fs::read_dir(ISO_PACKAGE_CACHE)
        .map(|d| d.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".pkg.tar.zst")).count())
        .unwrap_or(0);
    if carried > 0 && !ctx.dry_run {
        let live = std::fs::read_to_string("/etc/pacman.conf").context("reading /etc/pacman.conf")?;
        std::fs::write(conf, with_cache_dirs(&live, &["/mnt/var/cache/pacman/pkg/", &format!("{ISO_PACKAGE_CACHE}/")]))
            .with_context(|| format!("writing {conf}"))?;
        ctx.sudo("mkdir", &["-p", "/mnt/var/cache/pacman/pkg"])?;
        println!("  · {carried} packages come from this ISO; anything newer downloads");
        // `-c` keeps pacstrap from replacing that CacheDir list with the new
        // root's cache alone.
        args.extend(["-c", "-C", conf]);
    }
    args.push("/mnt");
    args.extend(BASE_PACKAGES);
    ctx.sudo("pacstrap", &args)
}

/// `conf` (a pacman.conf) with its CacheDir lines replaced by `dirs`. pacman
/// looks for a package in every CacheDir and downloads into the first writable
/// one.
fn with_cache_dirs(conf: &str, dirs: &[&str]) -> String {
    let mut out = String::new();
    for line in conf.lines() {
        let bare = line.trim_start().trim_start_matches('#').trim_start();
        if bare.starts_with("CacheDir") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
        if line.trim() == "[options]" {
            for d in dirs {
                out.push_str(&format!("CacheDir = {d}\n"));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 4. The manifest
// ---------------------------------------------------------------------------

/// A throwaway sudo user, so `manifest install` can run as non-root (paru and
/// makepkg refuse root). Removed again by [`remove_bootstrap_user`].
fn create_bootstrap_user(ctx: &Ctx) -> Result<()> {
    step("Preparing the installer account");
    ctx.shell(
        "arch-chroot /mnt bash -c 'id installer >/dev/null 2>&1 || useradd -m -G wheel installer; \
         echo \"installer ALL=(ALL) NOPASSWD: ALL\" > /etc/sudoers.d/00-installer'",
        true,
    )
}

/// Delete the bootstrap account and its passwordless sudo. Left behind, it
/// would be a standing root hole. Best-effort, but loud if it fails.
fn remove_bootstrap_user(ctx: &Ctx) {
    step("Removing the installer account");
    let removed = ctx.shell(
        "arch-chroot /mnt bash -c 'rm -f /etc/sudoers.d/00-installer; \
         pkill -9 -u installer 2>/dev/null; userdel -r -f installer 2>/dev/null || true'",
        true,
    );
    if removed.is_err() {
        println!("  · warning: couldn't fully remove the installer account: check `id installer`");
    }
}

/// Copy (or download) the manifest into the new root. It's readable only by
/// root and the installer account while the install runs, because the
/// person's password is written into it; [`sanitize_persisted_manifest`]
/// blanks that and opens it up again afterwards.
fn stage_manifest(choice: &str, ctx: &Ctx) -> Result<()> {
    step("Staging the manifest");
    if choice.starts_with("http://") || choice.starts_with("https://") {
        ctx.sudo("curl", &["-fsSL", "-o", STAGED, choice])?;
    } else {
        ctx.sudo("cp", &[&manifest_source(choice), STAGED])?;
    }
    ctx.shell(&format!("arch-chroot /mnt chown root:installer {STAGED_IN_ROOT} && chmod 640 {STAGED}"), true)?;
    if !ctx.dry_run {
        let raw = std::fs::read_to_string(STAGED).with_context(|| format!("reading {STAGED}"))?;
        if raw.trim().is_empty() {
            bail!("the staged manifest is empty: refusing to continue");
        }
        manifest::manifest::Manifest::from_str(&raw).context("the downloaded manifest is not a valid manifest")?;
    }
    Ok(())
}

/// Write the person's choices into the staged manifest as ordinary fields, so
/// the engine applies them like anything else a manifest declares:
///
/// * `boot`: a fresh disk must get a bootloader, so GRUB is added when the
///   manifest declares none (GRUB handles UEFI and BIOS).
/// * `users`: the account becomes the manifest's primary (first) user, with
///   the password, `wheel` and sudo. If the manifest already names a primary
///   user, that user is renamed, so the account gets the manifest's setup.
/// * `system.hostname`: the override, if given.
fn write_choices(plan: &InstallPlan, ctx: &Ctx) -> Result<()> {
    step("Writing your choices into the manifest");
    if ctx.dry_run {
        if let Some(a) = &plan.account {
            println!("  · would make `{}` the manifest's primary user, with sudo", sanitize_username(&a.username));
        }
        if let Some(h) = &plan.hostname {
            println!("  · would set system.hostname = {h}");
        }
        println!("  · would add a GRUB boot block if the manifest declares none");
        return Ok(());
    }
    let raw = std::fs::read_to_string(STAGED).with_context(|| format!("reading {STAGED}"))?;
    let mut doc: serde_json::Value = serde_json::from_str(&raw).context("the staged manifest is not JSON")?;
    let obj = doc.as_object_mut().context("the staged manifest is not a JSON object")?;

    if !obj.contains_key("boot") {
        obj.insert("boot".into(), serde_json::json!({ "loader": "grub" }));
        println!("  · no bootloader declared: added GRUB");
    }

    if let Some(acct) = &plan.account {
        let name = sanitize_username(&acct.username);
        if name.is_empty() {
            bail!("`{}` isn't a usable username", acct.username);
        }
        let users = obj.entry("users").or_insert_with(|| serde_json::json!([]));
        let list = users.as_array_mut().context("`users` in the manifest is not a list")?;
        let old = list.first().and_then(|u| u.get("name")).and_then(|n| n.as_str()).map(str::to_string);
        if list.is_empty() {
            list.push(serde_json::json!({ "name": name }));
        }
        let primary = list[0].as_object_mut().context("the manifest's first user is not an object")?;
        primary.insert("name".into(), name.clone().into());
        primary.insert("password".into(), acct.password.clone().into());
        primary.insert("sudo".into(), true.into());
        let groups = primary.entry("groups").or_insert_with(|| serde_json::json!([]));
        if let Some(g) = groups.as_array_mut() {
            if !g.iter().any(|v| v == "wheel") {
                g.push("wheel".into());
            }
        }
        match old {
            Some(old) if old != name => {
                repoint_home(obj, &old, &name);
                println!("  · the manifest's user `{old}` is now `{name}`, so your account gets its setup");
            }
            _ => println!("  · `{name}` is the primary user, with sudo"),
        }
    }

    if let Some(host) = plan.hostname.as_deref().map(str::trim).filter(|h| !h.is_empty()) {
        let system = obj.entry("system").or_insert_with(|| serde_json::json!({}));
        if let Some(sys) = system.as_object_mut() {
            sys.insert("hostname".into(), host.into());
            println!("  · hostname: {host}");
        }
    }

    let out = serde_json::to_string_pretty(&doc)?;
    std::fs::write(STAGED, out).with_context(|| format!("writing {STAGED}"))?;
    Ok(())
}

/// Manifests name their primary user's home in file paths and owners
/// (`/home/alice/…`, `alice:alice`), so renaming the user means rewriting them.
/// Engine gap: a manifest should be able to refer to "the primary user"
/// instead (see HANDOFF.md, "Engine gaps found by the rewrite").
fn repoint_home(obj: &mut serde_json::Map<String, serde_json::Value>, old: &str, new: &str) {
    let Some(files) = obj.get_mut("files").and_then(|f| f.as_array_mut()) else {
        return;
    };
    let (old_home, new_home) = (format!("/home/{old}/"), format!("/home/{new}/"));
    let old_owner = format!("{old}:{old}");
    for f in files.iter_mut().filter_map(|f| f.as_object_mut()) {
        if let Some(rest) = f.get("path").and_then(|p| p.as_str()).and_then(|p| p.strip_prefix(&old_home)) {
            let path = format!("{new_home}{rest}");
            f.insert("path".into(), path.into());
        }
        if f.get("owner").and_then(|o| o.as_str()) == Some(old_owner.as_str()) {
            f.insert("owner".into(), format!("{new}:{new}").into());
        }
    }
}

/// Lowercase, keep `[a-z0-9_-]`, and don't start with a digit or dash.
fn sanitize_username(raw: &str) -> String {
    let s: String = raw
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    s.trim_start_matches(|c: char| c.is_ascii_digit() || c == '-').to_string()
}

/// Survey answers for the manifest's `{{id}}` tokens, readable only by root and
/// the installer account (they may hold secrets). Deleted after the install.
fn write_answers(plan: &InstallPlan, ctx: &Ctx) -> Result<Option<&'static str>> {
    if plan.answers.is_empty() {
        return Ok(None);
    }
    step("Recording your answers");
    ctx.write_root(ANSWERS, &serde_json::to_string_pretty(&plan.answers)?)?;
    ctx.shell(&format!("arch-chroot /mnt chown root:installer {ANSWERS_IN_ROOT} && chmod 640 {ANSWERS}"), true)?;
    Ok(Some(ANSWERS_IN_ROOT))
}

/// Copy the `manifest` engine binary, which sits next to `manifest-os` on the
/// ISO, into the new root.
fn stage_binary(ctx: &Ctx) -> Result<()> {
    let exe = std::env::current_exe().context("locating the manifest-os binary")?;
    let engine = exe.with_file_name("manifest");
    if !ctx.dry_run && !engine.exists() {
        bail!("the `manifest` engine binary isn't next to {} (build with `-p manifest`)", exe.display());
    }
    ctx.sudo("install", &["-Dm755", &engine.to_string_lossy(), "/mnt/usr/local/bin/manifest"])
}

/// Run `manifest install` inside the new root as the installer account.
fn run_manifest(answers: Option<&str>, ctx: &Ctx) -> Result<()> {
    step("Applying the manifest");
    // A prebuilt paru baked into the ISO's package cache saves a 20-30 minute
    // source build; the engine's paru bootstrap picks it up from the target's
    // cache. Best-effort.
    if !ctx.dry_run {
        let _ = ctx.shell(
            "mkdir -p /mnt/var/cache/pacman/pkg && \
             cp -n /var/cache/pacman/pkg/paru-[0-9]*.pkg.tar.* /mnt/var/cache/pacman/pkg/ 2>/dev/null || true",
            true,
        );
    }
    let args = match answers {
        Some(a) => format!("install {STAGED_IN_ROOT} --answers {a}"),
        None => format!("install {STAGED_IN_ROOT}"),
    };
    let result = ctx.shell(&format!("arch-chroot /mnt runuser -l installer -c 'manifest {args}'"), true);
    if answers.is_some() && !ctx.dry_run {
        let _ = std::fs::remove_file(ANSWERS);
    }
    result
}

/// The manifest stays at /etc/manifest-install.json as the record of what was
/// installed, and the Settings app reads it, so it must hold no secrets: blank
/// the passwords the engine has already applied, then make it world-readable.
fn sanitize_persisted_manifest(ctx: &Ctx) {
    step("Scrubbing secrets from the saved manifest");
    if ctx.dry_run {
        println!("  · would blank user passwords in {STAGED_IN_ROOT}");
        return;
    }
    let Ok(raw) = std::fs::read_to_string(STAGED) else {
        return;
    };
    match manifest::history::scrub_secrets(&raw) {
        Ok(clean) if ctx.write_root(STAGED, &clean).is_ok() => {
            let _ = ctx.shell(&format!("chown root:root {STAGED} && chmod 644 {STAGED}"), true);
            println!("  · passwords blanked");
        }
        _ => println!("  · warning: couldn't scrub {STAGED_IN_ROOT}; it may still hold a password"),
    }
}

// ---------------------------------------------------------------------------
// 6. The boot order, and finishing up
// ---------------------------------------------------------------------------

/// On UEFI, put the new system's boot entry first in BootOrder, so a reboot
/// lands on it even with the install media still attached. Best-effort.
fn finalize_boot(uefi: bool, ctx: &Ctx) {
    if !uefi {
        return;
    }
    step("Setting UEFI boot priority");
    let _ = ctx.shell(
        "command -v efibootmgr >/dev/null 2>&1 || exit 0\n\
         n=$(efibootmgr | sed -n 's/^Boot\\([0-9A-Fa-f]\\{4\\}\\)\\* \\(ManifestOS\\|GRUB\\|Linux Boot Manager\\)$/\\1/p' | head -n1)\n\
         [ -z \"$n\" ] && exit 0\n\
         rest=$(efibootmgr | sed -n 's/^BootOrder: //p' | tr ',' '\\n' | grep -vix \"$n\" | paste -sd, -)\n\
         if [ -n \"$rest\" ]; then efibootmgr -o \"$n,$rest\" >/dev/null; else efibootmgr -o \"$n\" >/dev/null; fi\n\
         echo \"  · made boot entry $n the UEFI default\"",
        true,
    );
}

/// Copy the live install log (if the launcher captured one) onto the installed
/// system. Best-effort.
fn save_install_log(ctx: &Ctx) {
    let src = "/tmp/manifest-install.log";
    if ctx.dry_run || !Path::new(src).exists() || !Path::new("/mnt/var/log").exists() {
        return;
    }
    if std::fs::copy(src, "/mnt/var/log/manifest-install.log").is_ok() {
        println!("  · install log saved to /var/log/manifest-install.log");
    }
}

/// Sync, unmount the new system, and reboot into it.
pub fn reboot() {
    use std::process::Command;
    let _ = Command::new("sync").status();
    let _ = Command::new("umount").args(["-R", "/mnt"]).status();
    if Command::new("systemctl").arg("reboot").status().is_err() {
        let _ = Command::new("reboot").status();
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_paths_and_names_are_bundled() {
        assert_eq!(manifest_source("/nonexistent.json"), "/nonexistent.json");
        assert_eq!(manifest_source("my-setup.json"), "my-setup.json");
        assert_eq!(manifest_source("sway-pro"), "/usr/share/manifest-os/examples/sway-pro.json");
    }

    #[test]
    fn nvme_partitions_get_a_p() {
        assert_eq!(part_path("/dev/nvme0n1", 2), "/dev/nvme0n1p2");
        assert_eq!(part_path("/dev/sda", 2), "/dev/sda2");
    }

    #[test]
    fn usernames_are_made_safe() {
        assert_eq!(sanitize_username("  Ada Lovelace "), "adalovelace");
        assert_eq!(sanitize_username("9-bob"), "bob");
        assert_eq!(sanitize_username("!!!"), "");
    }

    #[test]
    fn renaming_the_user_repoints_their_files() {
        let mut doc = serde_json::json!({
            "files": [
                { "path": "/home/alice/.config/x", "owner": "alice:alice" },
                { "path": "/etc/y", "owner": "root:root" }
            ]
        });
        repoint_home(doc.as_object_mut().unwrap(), "alice", "ada");
        assert_eq!(doc["files"][0]["path"], "/home/ada/.config/x");
        assert_eq!(doc["files"][0]["owner"], "ada:ada");
        assert_eq!(doc["files"][1]["path"], "/etc/y");
    }

    #[test]
    fn cache_dirs_replace_the_old_ones_in_order() {
        let conf = "[options]\n#CacheDir    = /var/cache/pacman/pkg/\nHoldPkg = pacman\n\n[core]\nInclude = x\n";
        let got = with_cache_dirs(conf, &["/a/", "/b/"]);
        assert_eq!(got, "[options]\nCacheDir = /a/\nCacheDir = /b/\nHoldPkg = pacman\n\n[core]\nInclude = x\n");
    }
}
