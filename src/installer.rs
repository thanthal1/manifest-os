//! The installer: a disk and a manifest in, an installed Manifest OS out.
//!
//! It does only what a manifest can't:
//!
//! 1. **The live environment**: network, clock, mirrors, keyring.
//! 2. **The disk**: erase it or make room beside what's there, partition,
//!    encrypt, format, mount ([`crate::storage`], [`crate::alongside`]).
//! 3. **The base**: a minimal system of the distro the manifest is built on
//!    (`base`), `genfstab`.
//! 4. **The manifest**: run `manifest install` inside the new root, on the
//!    manifest with the person's choices written into it as ordinary fields
//!    (bootloader, account, hostname). It's put together and checked in step
//!    1, so one that can't be applied never costs anyone their disk.
//! 5. **Bedrock**: convert the finished root into Bedrock Linux
//!    ([`crate::bedrock`]).
//! 6. **The boot order**: make the firmware boot the new system.
//!
//! Anything about what the installed system *is* goes in step 4, as a manifest
//! field the engine applies. If the engine can't express something, the engine
//! changes. This file never grows a step that configures the installed system
//! by itself (see "Build philosophy" in README.md).
//!
//! RAID1 is still to come.

use crate::bedrock;
use crate::events::{self, stage, step};
use crate::plan::InstallPlan;
use anyhow::{anyhow, bail, Context, Result};
use manifest::base::Base;
use manifest::exec::Ctx;
use std::path::Path;

/// Where the manifest and the survey's answers wait for the engine. They hold
/// the person's password, so they're in the live system's memory and never on
/// the new disk: `arch-chroot` shows the new root the live `/run`, at the same
/// path. The installed system keeps its manifest in the engine's history
/// (`manifest current`), with passwords blanked.
const STAGE: &str = "/run/manifest-os-stage";
const STAGED: &str = "/run/manifest-os-stage/manifest.json";
const ANSWERS: &str = "/run/manifest-os-stage/answers.json";

/// Run a whole install. Destructive: erases `plan.disk`, or repartitions it.
pub fn execute(plan: &InstallPlan, ctx: &Ctx) -> Result<()> {
    if plan.disk.trim().is_empty() {
        bail!("no target disk given");
    }
    // Refuse the live medium, a partition, a read-only or too-small disk
    // before anything is touched, whichever front-end wrote the plan.
    let looked = crate::live::all_disks();
    let disk = match looked.as_deref().map_err(|e| anyhow!("{e:#}")).and_then(|all| crate::live::check_install_disk(&plan.disk, all)) {
        Ok(disk) => Some(disk),
        // A dry run may name a disk that isn't here.
        Err(_) if ctx.dry_run => None,
        Err(e) => return Err(e),
    };
    let uefi = is_uefi();
    let kept = crate::live::systems_kept(&looked.unwrap_or_default(), &plan.disk, plan.alongside.is_some());
    if let Some(problem) = plan.layout_problem(disk.as_ref(), uefi) {
        bail!("the disk can't be laid out like that: {problem}");
    }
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
    let before = match &plan.alongside {
        Some(_) if !ctx.dry_run => Some(crate::alongside::Table::read(&plan.disk)?),
        _ => None,
    };
    let result = run(plan, disk.as_ref(), &kept, uefi, ctx);
    // Into the log before it's saved, so a copy on a USB stick says why.
    if let Err(e) = &result {
        println!("\n✗ The install failed: {e:#}");
    }
    save_install_log(&plan.disk, ctx);
    if result.is_err() && secure_boot_code(ctx).is_some() {
        // The computer was asked to trust a key that's gone with this install.
        let _ = ctx.shell("arch-chroot /mnt mokutil --revoke-import", true);
    }
    if let (Some(before), Err(_)) = (before, &result) {
        crate::storage::release(&plan.disk, ctx);
        if let Err(e) = crate::alongside::undo(&plan.disk, &before, ctx) {
            println!("  · couldn't take the unfinished install off the disk: {e:#}");
        }
    }
    result
}

fn run(plan: &InstallPlan, disk: Option<&crate::live::Disk>, kept: &[String], uefi: bool, ctx: &Ctx) -> Result<()> {
    // 1. The live environment. Everything that can fail without touching the
    //    disk is checked here, before the disk is erased.
    stage(1);
    if let (Some(beside), Some(disk)) = (&plan.alongside, disk) {
        crate::alongside::check(disk, beside, ctx)?;
    }
    ensure_online(ctx)?;
    // The clock first: a manifest from a URL needs working HTTPS.
    fix_clock(ctx);
    step("Checking the manifest");
    let raw = read_manifest(&plan.manifest)?;
    let plan = &settle(plan, &raw, disk, kept, uefi)?;
    let (manifest, loaded) = prepare_manifest(plan, &raw, kept, ctx)?;
    let base = loaded.base.distro;
    if base == Base::Arch {
        choose_mirrors(plan.mirror.as_deref(), ctx);
        ensure_keyring(ctx)?;
    }
    step("Looking up the setup's packages");
    manifest::lookup::check(&loaded, ctx).context("the setup's packages can't all be installed")?;
    bedrock::precheck(ctx)?;

    // 2. The disk.
    stage(2);
    println!("  · layout: {}", plan.storage.summary());
    crate::storage::prepare(&plan.disk, &plan.storage, plan.alongside.as_ref(), uefi, base, ctx)?;
    setup_install_zram(ctx)?;

    // 3. The base.
    stage(3);
    let disk_tools = crate::storage::packages(&plan.storage, base);
    match base {
        Base::Arch => pacstrap(&disk_tools, &loaded, ctx)?,
        base => {
            step(&format!("Installing the base system ({})", base.name()));
            manifest::packages::build(&loaded, "/mnt", &disk_tools, None, ctx)?;
        }
    }
    ctx.shell(crate::storage::FSTAB, true)?;

    // 4. The manifest.
    stage(4);
    create_bootstrap_user(base, ctx)?;
    install_engine(base, ctx)?;
    let applied = stage_manifest(&manifest, &plan.answers, ctx).and_then(|answers| run_manifest(answers, ctx));
    // Whatever happened: the password goes, and so does the passwordless sudo.
    unstage_manifest(ctx);
    remove_bootstrap_user(ctx);
    applied?;
    if let Some(code) = secure_boot_code(ctx) {
        events::emit(&events::Event::SecureBoot { code: &code });
    }

    // 5. Bedrock.
    stage(5);
    bedrock::hijack(base, ctx)?;

    // 6. The boot order. What it starts is on the disk by then, for good.
    ctx.sudo("sync", &[])?;
    stage(6);
    finalize_boot(uefi, base, ctx);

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

/// The base system is downloaded during install, so fail early and clearly.
fn ensure_online(ctx: &Ctx) -> Result<()> {
    step("Checking internet connection");
    if ctx.dry_run {
        return Ok(());
    }
    if !crate::live::wait_online(30) {
        bail!(
            "No internet connection. Connect to Wi-Fi or plug in an Ethernet cable, then try again: \
             the package databases and the setup's packages are downloaded during install."
        );
    }
    println!("  · online");
    Ok(())
}

/// Set the clock from an HTTPS `Date:` header. A machine with a dead CMOS
/// battery boots with a wrong date, and pacman then rejects every signature as
/// not yet valid. NTP stays off for the install: it can step the clock backward
/// between `pacman-key --init` and `--populate` and break the keyring.
/// Best-effort. The computer's own clock is set in the background: that waits
/// for a second to begin.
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
         hwclock --systohc >/dev/null 2>&1 &",
        true,
    );
    let _ = ctx.shell("printf '  · clock set to '; date -u '+%Y-%m-%d %H:%M:%S UTC'", true);
}

/// Point pacman at Arch's own two mirrors plus the best of the rest, and use a
/// curl downloader that is patient with a slow mirror (pacman's own aborts at
/// <1 byte/s for 10 s, which killed real installs) but not with a dead one: a
/// transfer stalled for a minute is retried, resuming where it stopped, and
/// after five tries pacman moves on to the next mirror. Without the stall
/// limit one dead connection hung an install for over an hour.
///
/// The rest are picked by the score Arch's mirror status gives them (up to
/// date, quick to answer, seldom down). Then the first ten are timed from here,
/// all at once for three seconds at most, and the quickest goes first: the same
/// connection has seen 12 kB/s from one and 210 from another. (reflector can
/// time them itself, but downloads a whole database from each, which never
/// finished.)
/// `first`, the plan's own mirror, goes before them all, untimed.
///
/// pacstrap copies the list, which a new system needs one of. pacman downloads by
/// itself, several packages at once, and takes the next mirror when one goes quiet.
/// (With a command of ours for that, it got one at a time over a new connection each,
/// and waited two seconds at every list whose signature no mirror has.)
/// Best-effort.
fn choose_mirrors(first: Option<&str>, ctx: &Ctx) {
    if ctx.dry_run {
        return;
    }
    step("Choosing package mirrors");
    let _ = ctx.shell(&mirror_script(first, "/etc/pacman.d/mirrorlist"), true);
}

fn mirror_script(first: Option<&str>, list: &str) -> String {
    let first = first.map_or(String::new(), |m| format!("printf 'Server = %s\\n' '{}'; ", m.replace('\'', "'\\''")));
    format!(
        "all=$(printf 'Server = https://%s.mirror.pkgbuild.com/$repo/os/$arch\\n' geo fastly; \
           if command -v reflector >/dev/null 2>&1; then \
             timeout 45 reflector --protocol https --completion-percent 100 --score 8 --sort score \
               2>/dev/null | grep '^Server' | grep -v 'mirror\\.pkgbuild\\.com'; \
           fi); \
         timed=$(printf '%s\\n' \"$all\" | head -n 10 | {{ n=0; while IFS= read -r line; do n=$((n+1)); ( \
           url=$(printf '%s' \"${{line#Server = }}\" | sed 's|[$]repo|extra|; s|[$]arch|x86_64|'); \
           speed=$(curl -sfL --connect-timeout 2 --max-time 3 -o /dev/null -w '%{{speed_download}}' \"$url/extra.db\" 2>/dev/null); \
           printf '%s %s %s\\n' \"${{speed:-0}}\" $n \"$line\" \
         ) & done; wait; }} | sort -k1,1nr -k2,2n); \
         {{ {first}printf '%s\\n' \"$timed\" | cut -d' ' -f3-; printf '%s\\n' \"$all\" | tail -n +11; }} > {list}; \
         echo \"  · $(grep -c '^Server' {list}) mirrors to try in turn, the quickest first: $(grep -m1 '^Server' {list} | cut -d/ -f3)\""
    )
}

/// An empty live keyring makes pacstrap fail signature checks. Idempotent.
fn ensure_keyring(ctx: &Ctx) -> Result<()> {
    step("Preparing package keyring");
    // The live system does this as it starts, and it's active once it's done.
    if !ctx.dry_run && crate::live::active("pacman-init.service") {
        println!("  · the live system has prepared it");
        return Ok(());
    }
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

/// The text of the chosen manifest, wherever it is.
fn read_manifest(choice: &str) -> Result<String> {
    let raw = if manifest::follow::is_remote(choice) {
        manifest::follow::read(choice)?
    } else {
        let src = manifest_source(choice);
        std::fs::read_to_string(&src).with_context(|| format!("can't read the manifest at {src}"))?
    };
    if raw.trim().is_empty() {
        bail!("the manifest ({choice}) is empty");
    }
    Ok(raw)
}

/// Fill in what the plan leaves open about the disk, from what the setup asks for
/// with these answers, as far as the computer can start from it.
fn settle(plan: &InstallPlan, raw: &str, disk: Option<&crate::live::Disk>, kept: &[String], uefi: bool) -> Result<InstallPlan> {
    let wants = if plan.storage.settled {
        Default::default()
    } else {
        crate::plan::wanted(raw, &plan.answers).with_context(|| format!("the manifest ({}) can't be installed", plan.manifest))?
    };
    let (plan, notes) = plan.settled(uefi, kept, &wants, disk)?;
    for note in notes {
        println!("  · {note}");
    }
    match plan.layout_problem(disk, uefi) {
        Some(problem) => bail!("the disk can't be laid out like that: {problem}"),
        None => Ok(plan),
    }
}

/// Put together the manifest to install, and make sure the engine will accept
/// it, while the disk is still untouched: get it, write the person's choices
/// into it as ordinary fields ([`InstallPlan::write_into`]), then load it with
/// their answers and check it with the engine's own code, the same that
/// `manifest install` begins with. Changes nothing, so a dry run does it too:
/// a front-end can dry-run a plan to learn whether it would be accepted.
///
/// Returns the manifest with the choices in it, and what it comes to here with
/// the answers filled in. The first is what gets installed: the answers stay
/// apart, for the engine to fill in on the machine.
fn prepare_manifest(plan: &InstallPlan, raw: &str, kept: &[String], ctx: &Ctx) -> Result<(String, manifest::manifest::Manifest)> {
    let mut doc: serde_json::Value =
        serde_json::from_str(raw).with_context(|| format!("the manifest ({}) is not JSON", plan.manifest))?;
    // As the front-end showed it, but that a package nobody knew this base doesn't
    // have comes from Arch too.
    if let (Some(base), Some(root), false) = (&plan.base, doc.as_object_mut(), ctx.dry_run) {
        for note in manifest::port::looked_up(root, base)? {
            println!("  · {note}");
        }
    }
    for note in plan.write_into(&mut doc, kept)? {
        println!("  · {note}");
    }
    if let Some(note) = plan.write_wifi_into(&mut doc, crate::live::joined_wifi().as_ref()) {
        println!("  · {note}");
    }
    let text = serde_json::to_string_pretty(&doc)?;
    let loaded = manifest::load::load(&text, &plan.answers, false)
        .and_then(|loaded| manifest::install::check(&loaded.manifest).map(|()| loaded.manifest))
        .with_context(|| format!("the manifest ({}) can't be installed", plan.manifest))?;
    println!("  · the engine accepts it");
    for w in manifest::advice::warnings(&loaded) {
        crate::events::warn(&w);
    }
    Ok((text, loaded))
}

// ---------------------------------------------------------------------------
// 2. The disk
// ---------------------------------------------------------------------------

/// Compressed RAM swap for the install itself, so low-memory machines survive
/// pacstrap and AUR builds. Live environment only: the installed system's is the
/// manifest's (`system.zram`, on in assets/base.json).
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
# zswap would compress everything a second time.
echo N > /sys/module/zswap/parameters/enabled 2>/dev/null || true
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
/// doesn't prompt between `initramfs` providers; the engine downloads with
/// `curl`.
pub const BASE_PACKAGES: [&str; 7] = ["base", "linux", "linux-firmware", "mkinitcpio", "sudo", "curl", "git"];

/// Where the live ISO keeps the package files of [`BASE_PACKAGES`], the disk
/// tools ([`crate::storage::ALL_PACKAGES`]) and their dependencies (iso/build.sh puts them there). Only pacstrap reads them: the
/// engine's later installs run in the new root, which can't see the ISO. Read-only, and possibly older than the mirrors: pacman takes a
/// file from here only when it's exactly the version it wants.
pub const ISO_PACKAGE_CACHE: &str = "/usr/share/manifest-os/pkg";

/// Install [`BASE_PACKAGES`] and the disk tools, without what the engine would replace
/// right after. For that reason too, if the manifest has a day for its packages, these
/// are of that day.
fn pacstrap(disk_tools: &[&str], manifest: &manifest::manifest::Manifest, ctx: &Ctx) -> Result<()> {
    let day = manifest.repos.snapshot.as_deref();
    let later = manifest::packages::not_in_base(manifest)?;
    step("Installing the base system (pacstrap)");
    let mut args = vec!["-K"];
    let conf = "/tmp/manifest-os-pacstrap.conf";
    let carried = std::fs::read_dir(ISO_PACKAGE_CACHE)
        .map(|d| d.flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".pkg.tar.zst")).count())
        .unwrap_or(0);
    if !ctx.dry_run {
        let live = std::fs::read_to_string("/etc/pacman.conf").context("reading /etc/pacman.conf")?;
        let mut text = manifest::snapshot::conf_for(&live, day, Path::new("/tmp"))?;
        // pacman looks for hooks in the running system, whatever root it's given.
        text = with_dirs(&text, "HookDir", &["/mnt/etc/pacman.d/hooks/"]);
        if carried > 0 {
            text = with_dirs(&text, "CacheDir", &["/mnt/var/cache/pacman/pkg/", &format!("{ISO_PACKAGE_CACHE}/")]);
            ctx.sudo("mkdir", &["-p", "/mnt/var/cache/pacman/pkg"])?;
            println!("  · {carried} packages come from this ISO; other versions download");
            // Keeps pacstrap from replacing that CacheDir list with the new
            // root's cache alone.
            args.push("-c");
        }
        std::fs::write(conf, text).with_context(|| format!("writing {conf}"))?;
        args.extend(["-C", conf]);
    }
    // Built once, by the engine, when everything that goes in it is there.
    manifest::initramfs::hold("/mnt", ctx)?;
    args.push("/mnt");
    args.extend(BASE_PACKAGES.iter().filter(|p| !later.contains(p)));
    args.extend(disk_tools);
    let args: Vec<String> = args.into_iter().map(manifest::exec::quote).collect();
    ctx.shell(&manifest::strata::retried(&format!("pacstrap {}", args.join(" "))), true)
}

/// `conf` (a pacman.conf) with its lines for `key` replaced by `dirs`. pacman
/// looks for a package in every CacheDir and downloads into the first writable
/// one.
fn with_dirs(conf: &str, key: &str, dirs: &[&str]) -> String {
    let mut out = String::new();
    for line in conf.lines() {
        let bare = line.trim_start().trim_start_matches('#').trim_start();
        if bare.starts_with(key) {
            continue;
        }
        out.push_str(line);
        out.push('\n');
        if line.trim() == "[options]" {
            for d in dirs {
                out.push_str(&format!("{key} = {d}\n"));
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
fn create_bootstrap_user(base: Base, ctx: &Ctx) -> Result<()> {
    step("Preparing the installer account");
    ctx.shell(
        &format!(
            "{IN_ROOT} bash -c 'id installer >/dev/null 2>&1 || useradd -m -s /bin/bash -G {} installer; \
             echo \"installer ALL=(ALL) NOPASSWD: ALL\" > /etc/sudoers.d/00-installer'",
            base.administrators()
        ),
        true,
    )
}

/// Runs a program in the new system. With a path of its own: the live system's
/// leaves out `/usr/sbin`, which is a folder like any other on Debian.
pub(crate) const IN_ROOT: &str = "arch-chroot /mnt /usr/bin/env PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// Delete the bootstrap account and its passwordless sudo. Left behind, it
/// would be a standing root hole. Best-effort, but loud if it fails.
fn remove_bootstrap_user(ctx: &Ctx) {
    step("Removing the installer account");
    let removed = ctx.shell(
        &format!("{IN_ROOT} bash -c 'rm -f /etc/sudoers.d/00-installer; \
         pkill -9 -u installer 2>/dev/null; userdel -r -f installer 2>/dev/null || true'"),
        true,
    );
    if removed.is_err() {
        events::warn("The temporary installer account couldn't be fully removed. It can use sudo without a password: delete it with `sudo userdel -rf installer` and `sudo rm -f /etc/sudoers.d/00-installer`.");
    }
}

/// Hand the manifest and the survey's answers to the engine, in memory
/// ([`STAGE`]) and readable only by root and the installer account. Returns
/// where the answers are, if there are any.
fn stage_manifest(
    manifest: &str,
    answers: &serde_json::Map<String, serde_json::Value>,
    ctx: &Ctx,
) -> Result<Option<&'static str>> {
    step("Handing the manifest to the engine");
    // The folder comes first, closed, so the files are never readable.
    ctx.shell(&format!("rm -rf {STAGE} && install -d -m 700 {STAGE}"), true)?;
    ctx.write_root(STAGED, manifest)?;
    if !answers.is_empty() {
        ctx.write_root(ANSWERS, &serde_json::to_string_pretty(answers)?)?;
    }
    ctx.shell(&format!("{IN_ROOT} sh -c 'chown -R root:installer {STAGE} && chmod 640 {STAGE}/* && chmod 750 {STAGE}'"), true)
        .context("the new system can't see the staged manifest")?;
    Ok((!answers.is_empty()).then_some(ANSWERS))
}

fn unstage_manifest(ctx: &Ctx) {
    if ctx.sudo("rm", &["-rf", STAGE]).is_err() {
        println!("  · warning: couldn't delete {STAGE}; it's gone when this computer restarts");
    }
}

/// Where the live ISO keeps the engine as a package for each base (iso/build.sh
/// puts them there).
const ENGINE_PACKAGE: &str = "/usr/share/manifest-os/engine";

/// Install the engine into the new root, as the package it's updated as later.
/// Never as a loose file: one in /usr/local/bin would go before every update.
fn install_engine(base: Base, ctx: &Ctx) -> Result<()> {
    step("Installing the manifest engine");
    let (ending, cache) = match base {
        Base::Arch => (".pkg.tar.zst", "/var/cache/pacman/pkg"),
        Base::Debian | Base::Ubuntu => (".deb", "/var/cache/apt/archives"),
        Base::Fedora => (".rpm", "/var/cache/libdnf5"),
        Base::OpenSuse => (".rpm", "/var/cache/manifest-os"),
    };
    let package = std::fs::read_dir(ENGINE_PACKAGE)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .find(|n| n.starts_with("manifest") && n.ends_with(ending));
    let package = match package {
        Some(p) => p,
        None if ctx.dry_run => format!("manifest{ending}"),
        None => bail!("this live system has no engine package for {} in {ENGINE_PACKAGE}", base.name()),
    };
    // The cache keeps it, so there's a version to go back to after an update.
    ctx.sudo("install", &["-Dm644", "-t", &format!("/mnt{cache}"), &format!("{ENGINE_PACKAGE}/{package}")])?;
    let install = match base {
        Base::Arch => "pacman -U --noconfirm",
        Base::Debian | Base::Ubuntu => "DEBIAN_FRONTEND=noninteractive apt-get -y install",
        Base::Fedora => "dnf5 -y install",
        // What it needs is there, and zypper would look at every repository first.
        Base::OpenSuse => "rpm -U",
    };
    ctx.shell(&format!("{IN_ROOT} sh -c '{install} {cache}/{package}'"), true)
}

/// The code the engine has the person type at the next start, if the computer
/// must be told to trust the new system's key.
fn secure_boot_code(ctx: &Ctx) -> Option<String> {
    let code = ctx.output(true, "cat", &[&format!("/mnt{}", manifest::secureboot::CODE)]).ok()?;
    Some(code).filter(|c| !c.is_empty())
}

/// Run `manifest install` inside the new root as the installer account.
fn run_manifest(answers: Option<&str>, ctx: &Ctx) -> Result<()> {
    step("Applying the manifest");
    // Packages the live system has in its cache don't need downloading: a
    // prebuilt paru baked into the ISO, which saves the engine a 20-30 minute
    // source build, and whatever scripts/vm-test.sh kept from earlier runs.
    // pacman takes one only if it's exactly the version it wants. Best-effort.
    if !ctx.dry_run && Path::new("/mnt/etc/pacman.conf").exists() {
        let _ = ctx.shell(
            "mkdir -p /mnt/var/cache/pacman/pkg && \
             cp -n /var/cache/pacman/pkg/*.pkg.tar.* /mnt/var/cache/pacman/pkg/ 2>/dev/null || true",
            true,
        );
    }
    let args = match answers {
        Some(a) => format!("install {STAGED} --before-bedrock --answers {a}"),
        None => format!("install {STAGED} --before-bedrock"),
    };
    // No terminal to ask on: [`prepare_manifest`] made sure nothing is left to ask.
    ctx.shell(&format!("{IN_ROOT} runuser -l installer -c 'manifest {args}' </dev/null"), true)
}

// ---------------------------------------------------------------------------
// 6. The boot order, and finishing up
// ---------------------------------------------------------------------------

/// On UEFI, put the new system's boot entry first in BootOrder, so a reboot
/// lands on it even with the install media still attached. Best-effort.
fn finalize_boot(uefi: bool, base: Base, ctx: &Ctx) {
    if !uefi {
        return;
    }
    step("Setting UEFI boot priority");
    let _ = ctx.shell(&boot_first(base.esp()), true);
}

/// [`BOOT_FIRST`] with the EFI partition where this system has it.
fn boot_first(esp: &str) -> String {
    BOOT_FIRST.replace("/mnt/boot", &format!("/mnt{esp}"))
}

/// By the disk's EFI partition, not by name alone: another Linux beside this
/// one can have a "GRUB" or "Linux Boot Manager" too. efibootmgr prints the
/// name, a tab, and the partition's ID with the file's path.
const BOOT_FIRST: &str = "command -v efibootmgr >/dev/null 2>&1 || exit 0\n\
         esp=$(findmnt -nro PARTUUID /mnt/boot)\n\
         [ -n \"$esp\" ] || exit 0\n\
         n=$(efibootmgr -v | grep -i \"$esp\" | sed -n 's/^Boot\\([0-9A-Fa-f]\\{4\\}\\)[* ] *\\(ManifestOS\\|Linux Boot Manager\\)[[:space:]].*/\\1/p' | head -n1)\n\
         if [ -z \"$n\" ]; then echo '  · this computer kept no boot entry for Manifest OS: it starts from the disk itself'; exit 0; fi\n\
         rest=$(efibootmgr | sed -n 's/^BootOrder: //p' | tr ',' '\\n' | grep -vix \"$n\" | paste -sd, -)\n\
         if [ -n \"$rest\" ]; then efibootmgr -o \"$n,$rest\" >/dev/null; else efibootmgr -o \"$n\" >/dev/null; fi\n\
         echo \"  · made boot entry $n the UEFI default\"";

/// Copy the install log onto the installed system, if it got that far, and
/// onto every writable USB stick (docs/installer-plan.md, D10). Best-effort.
fn save_install_log(target_disk: &str, ctx: &Ctx) {
    let src = Path::new(crate::log::LOG);
    if ctx.dry_run || !src.exists() {
        return;
    }
    crate::log::settle();
    if Path::new("/mnt/var/log").is_dir() {
        let dest = "/mnt/var/log/manifest-install.log";
        if std::fs::copy(src, dest).is_ok() {
            println!("  · the install log is on the installed system: /var/log/manifest-install.log");
            events::emit(&events::Event::LogSaved { path: "/var/log/manifest-install.log", place: "target" });
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let saved = crate::live::save_to_usb(src, &format!("manifest-install-{stamp}.log"), target_disk);
    if saved.is_empty() {
        println!("  · no writable USB stick to save a copy of the log on");
    }
    for (device, path) in &saved {
        println!("  · a copy of the log is on the USB stick {device}: {path}");
        events::emit(&events::Event::LogSaved { path, place: "usb" });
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

    /// With an `efibootmgr` that prints what version 18 does.
    #[test]
    fn the_boot_entry_on_our_own_partition_goes_first() {
        let dir = std::env::temp_dir().join(format!("manifest-os-order-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let entry = |n: &str, name: &str, id: &str| format!("Boot{n}* {name}\tHD(1,GPT,{id},0x800,0x113000)/\\EFI\\x.efi");
        let listed = [
            "BootCurrent: 0003".to_string(),
            "BootOrder: 0003,0001,0002,000A".into(),
            entry("0001", "Linux Boot Manager", "aaaa-1"),
            entry("0002", "ManifestOS", "aaaa-1"),
            "Boot0003* UEFI USB Stick\tPciRoot(0x0)".into(),
            entry("000A", "ManifestOS", "BBBB-2"),
        ];
        std::fs::write(dir.join("listed"), listed.join("\n") + "\n").unwrap();
        let tool = |name: &str, text: String| {
            std::fs::write(dir.join(name), text).unwrap();
            assert!(std::process::Command::new("chmod").arg("+x").arg(dir.join(name)).status().unwrap().success());
        };
        let d = dir.display();
        tool("efibootmgr", format!("#!/bin/sh\nif [ \"$1\" = -o ]; then echo \"$2\" > {d}/order; else cat {d}/listed; fi\n"));
        let order = |ours: &str| {
            tool("findmnt", format!("#!/bin/sh\necho {ours}\n"));
            let _ = std::fs::remove_file(dir.join("order"));
            let path = format!("{d}:{}", std::env::var("PATH").unwrap());
            assert!(std::process::Command::new("sh").args(["-c", BOOT_FIRST]).env("PATH", path).status().unwrap().success());
            std::fs::read_to_string(dir.join("order")).ok()
        };
        assert_eq!(order("bbbb-2").as_deref(), Some("000A,0003,0001,0002\n"));
        assert_eq!(order("cccc-3"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Run for real, with a `curl` that knows how quick each mirror is.
    #[test]
    fn the_quickest_mirror_goes_first() {
        let dir = std::env::temp_dir().join(format!("manifest-os-mirrors-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = |name: &str| dir.join(name).to_str().unwrap().to_string();
        let tool = |name: &str, text: &str| {
            std::fs::write(at(name), text).unwrap();
            assert!(std::process::Command::new("chmod").args(["+x", &at(name)]).status().unwrap().success());
        };
        tool("reflector", "#!/bin/sh\necho '# note'\nfor h in dead fast slow; do echo \"Server = https://$h.org/\\$repo/os/\\$arch\"; done\n");
        tool("curl", "#!/bin/sh\ncase \"$*\" in *//fast.org/extra/os/x86_64/extra.db) printf 90000;; *dead*) printf 0; exit 7;; *) printf 100;; esac\n");
        let run = |first| {
            let script = mirror_script(first, &at("list"));
            let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
            assert!(std::process::Command::new("sh").args(["-c", &script]).env("PATH", path).status().unwrap().success());
            let list = std::fs::read_to_string(at("list")).unwrap();
            list.lines().map(|l| l.strip_prefix("Server = ").unwrap().to_string()).collect::<Vec<_>>()
        };
        let server = |host: &str| format!("https://{host}/$repo/os/$arch");
        let ranked = ["fast.org", "geo.mirror.pkgbuild.com", "fastly.mirror.pkgbuild.com", "slow.org", "dead.org"].map(server);
        assert_eq!(run(None), ranked);
        let own = "http://mirror.lan/$repo/os/$arch";
        assert_eq!(run(Some(own))[..2], [own.to_string(), ranked[0].clone()]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cache_dirs_replace_the_old_ones_in_order() {
        let conf = "[options]\n#CacheDir    = /var/cache/pacman/pkg/\nHoldPkg = pacman\n\n[core]\nInclude = x\n";
        let got = with_dirs(conf, "CacheDir", &["/a/", "/b/"]);
        assert_eq!(got, "[options]\nCacheDir = /a/\nCacheDir = /b/\nHoldPkg = pacman\n\n[core]\nInclude = x\n");
    }

    /// Everything about a manifest that can be wrong is found by
    /// `prepare_manifest`, which runs before the disk is touched.
    #[test]
    fn a_manifest_that_cant_be_installed_is_refused_before_the_disk() {
        let dir = std::env::temp_dir().join(format!("manifest-os-prepare-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let try_it = |name: &str, manifest: &str, extra: &str| {
            let file = dir.join(name);
            std::fs::write(&file, manifest).unwrap();
            let plan = format!(r#"{{"disk":"/dev/null","manifest":"{}"{extra}}}"#, file.display());
            { let plan: InstallPlan = serde_json::from_str(&plan).unwrap(); read_manifest(&plan.manifest).and_then(|raw| prepare_manifest(&plan, &raw, &[], &Ctx::new(true))) }.map_err(|e| format!("{e:#}"))
        };
        let asks = r#"{"schema_version":"1.0.0","survey":[{"id":"wm","type":"text","label":"WM","required":true}],"desktop":"{{wm}}"}"#;

        assert!(try_it("a.json", "<html>404</html>", "").unwrap_err().contains("not JSON"));
        assert!(try_it("b.json", asks, "").unwrap_err().contains("`wm` is required"));
        // Only wrong once the answers are in.
        assert!(try_it("c.json", asks, r#","answers":{"wm":"swya"}"#).unwrap_err().contains("unknown desktop `swya`"));
        // Only wrong once the account is in.
        let users = r#"{"schema_version":"1.0.0","users":{"name":"x"}}"#;
        assert!(try_it("d.json", users, r#","account":{"username":"ada","password":"pw"}"#).unwrap_err().contains("not a list"));
        let (good, loaded) = try_it("e.json", asks, r#","answers":{"wm":"sway"},"hostname":"box""#).unwrap();
        assert_eq!(loaded.desktop.as_deref(), Some("sway"));
        assert!(good.contains(r#""hostname": "box""#) && good.contains("{{wm}}"), "{good}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_url_that_doesnt_answer_is_refused_before_the_disk() {
        // Nothing listens on port 1.
        assert!(read_manifest("http://127.0.0.1:1/x.json").unwrap_err().to_string().contains("couldn't download"));
    }
}
