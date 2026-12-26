//! Bedrock Linux as Manifest OS's base.
//!
//! Bedrock installs by *hijacking* an existing install: its installer converts
//! the running root in place, moves the distro's init aside, and finishes on the
//! next boot. Manifest OS installs plain Arch, lets the engine apply the
//! manifest to it, and then hijacks that root, so the installed system is
//! Bedrock with the Arch install as its first stratum (named `arch`).
//!
//! What the 0.7 hijack needs, read from its installer source
//! (bedrocklinux-userland, branch 0.7, `src/installer/installer.sh`):
//!
//! * root, a writable root filesystem with xattrs and file capabilities (ext4
//!   is fine), and `sha1sum`;
//! * FUSE: `/dev/fuse` and `fuse` in `/proc/filesystems`. `arch-chroot`
//!   bind-mounts the live system's `/dev` and `/proc`, so the live kernel must
//!   have the module loaded;
//! * no GRUB on btrfs/ZFS;
//! * no network: the payload is embedded in the script;
//! * one prompt: it reads a line from stdin and continues only if it is exactly
//!   `Not reversible!`. There is no flag to skip it.
//!
//! It checks nothing about PID 1 or chroots, so it runs inside `arch-chroot`.
//! Bedrock's userland is GPL-2.0. Manifest OS never vendors it: the ISO build
//! downloads the pinned release script ([`VERSION`]) and the installer runs it.
//! Fixes that Bedrock hasn't released yet are patches in `iso/bedrock/`, each
//! saying what it waits for upstream; the ISO build puts them in that script.

use crate::events::{self, step};
use anyhow::{bail, Context, Result};
use crate::installer::IN_ROOT;
use manifest::base::Base;
use manifest::exec::Ctx;
use std::path::Path;

/// The Bedrock release the ISO bakes in. Bump it together with the checksum
/// pin in `iso/bedrock.sha256` and the commit in `iso/bedrock/build.sh`, and
/// delete the patches there that it has.
pub const VERSION: &str = "0.7.31";

/// Where `iso/build.sh` puts the release script on the live ISO.
const ON_ISO: &str = "/usr/share/manifest-os/bedrock/bedrock-linux-x86_64.sh";
/// Where it is copied for the hijack, as seen from the live system and from
/// inside the new root.
const STAGED: &str = "/mnt/root/bedrock-linux-installer.sh";
const STAGED_IN_ROOT: &str = "/root/bedrock-linux-installer.sh";

/// Before the disk is touched: the script is on the ISO and FUSE works.
pub fn precheck(ctx: &Ctx) -> Result<()> {
    step("Checking the Bedrock installer");
    if ctx.dry_run {
        println!("  · would check {ON_ISO} (Bedrock {VERSION}) and load the fuse module");
        return Ok(());
    }
    if !Path::new(ON_ISO).is_file() {
        bail!("the Bedrock installer isn't on this ISO ({ON_ISO}); rebuild the ISO with iso/build.sh");
    }
    let _ = ctx.sudo("modprobe", &["fuse"]);
    let listed = std::fs::read_to_string("/proc/filesystems").is_ok_and(|f| f.split_whitespace().any(|w| w == "fuse"));
    if !Path::new("/dev/fuse").exists() || !listed {
        bail!("FUSE isn't available on the live system, and Bedrock's hijack needs it");
    }
    println!("  · Bedrock {VERSION} installer present; FUSE available");
    Ok(())
}

/// Convert the installed root at /mnt into Bedrock Linux. Runs last, after the
/// manifest has been applied: the hijack moves init aside, and the conversion
/// completes on the first boot.
pub fn hijack(base: Base, ctx: &Ctx) -> Result<()> {
    step("Converting the system to Bedrock Linux");
    ctx.sudo("install", &["-Dm700", ON_ISO, STAGED])?;
    // The stratum name is the argument after --hijack.
    let result = ctx.shell(
        &format!("printf 'Not reversible!\\n' | {IN_ROOT} sh {STAGED_IN_ROOT} --hijack {}", base.key()),
        true,
    );
    let _ = ctx.sudo("rm", &["-f", STAGED]);
    result.context("Bedrock's hijack failed")?;
    if !ctx.dry_run && !Path::new("/mnt/bedrock/complete-hijack-install").exists() {
        bail!("Bedrock's hijack exited cleanly but didn't stage its first-boot step (/bedrock/complete-hijack-install)");
    }
    println!("  · the {} install is now Bedrock's `{}` stratum; the first boot completes the conversion", base.name(), base.key());
    // The manifest was applied before there was a Bedrock to configure. The
    // engine has the parts that were waiting: Bedrock's settings and its name.
    // Without them the system still boots, so this can't fail the install.
    if let Err(e) = ctx.shell(&format!("{IN_ROOT} manifest bedrock"), true) {
        events::warn(&format!("Bedrock Linux kept its default settings. Run `sudo manifest bedrock` on the new system to apply yours. ({e:#})"));
    }
    Ok(())
}

