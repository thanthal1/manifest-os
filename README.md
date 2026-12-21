# Manifest OS

> *Declare it. Share it. Deploy it.*

A metadistribution built on [`manifest`](https://github.com/thanthal1/manifest): you don't
install Manifest OS and then configure it — you pick a manifest, and the
installer builds the system it describes. It partitions the disk, bootstraps a
base system, then hands the new root to the `manifest` engine
(`manifest install`, run inside it), which does everything else: packages, the
desktop, users, theme, services, the bootloader.

```bash
manifest-os provision ./my-setup.json --disk /dev/sda   # or boot the ISO
```

This project owns what a manifest deliberately doesn't: the disk, the base
system, the first boot, and the apps that sit on top of an installed system.

## Build philosophy: fix the engine, not the OS

Manifest OS is built *with* `manifest`, and it's the engine's stress test. When
Manifest OS needs something a manifest can't express, the fix goes into the
engine: a new field, a better step, a bug fixed there. Never a workaround here.

This is the rule everything else follows, because drifting from it breaks the
whole idea. Each workaround in the installer hides a gap that the next manifest
author falls into. And once the OS stops depending on the engine for something,
the engine stops being tested on it.

**What belongs in Manifest OS, and nothing else:**

- the disk: partitioning, filesystems, encryption, LVM/RAID, swap partitions,
  mounting
- bringing up the base system the engine runs in (`pacstrap` today), and the
  firmware boot order
- the live environment: the ISO, network bring-up, mirrors, the clock, the
  keyring
- front-ends that collect choices: the TUI, the GUI, `provision`, System
  Snapshots
- distribution: packaging, signing, the marketplace

**Everything about what the installed system *is*** (packages, drivers, users,
services, login, branding, settings) is a manifest's job. An installer choice
becomes a manifest field that the engine applies, not a command the installer
runs itself. `apply_system_overrides`, `personalize_manifest` and
`ensure_boot_block` already work this way: they write the chosen timezone,
account and bootloader into the staged manifest before `manifest install` runs.

**The test for any change here:** could a manifest say this? If yes, it goes
into the engine first, and this repo picks it up with `cargo update -p manifest`.

The steps that don't follow this yet are listed in [HANDOFF.md](HANDOFF.md#known-drift-installer-steps-that-should-be-manifest-fields).

## What's here

| Part | What it is |
|---|---|
| [`src/installer.rs`](src/installer.rs), [`src/probe.rs`](src/probe.rs) | partition → format → mount → bootstrap a base → `manifest install` |
| [`src/tui.rs`](src/tui.rs), [`src/main.rs`](src/main.rs) | `manifest-os tui` (guided text installer) and `manifest-os provision` (headless) |
| [`src/bin/manifest-gui`](src/bin/manifest-gui) | the GTK4 graphical installer |
| [`src/bin/manifest-center`](src/bin/manifest-center) | System Snapshots, the desktop app on installed systems |
| [`iso/`](iso/README.md) | the archiso profile and build script |
| [`packaging/`](packaging/README.md) | the signed pacman repo that updates every component |
| [`marketplace/`](marketplace/README.md) | the review pipeline for shared manifests |
| [`scripts/`](scripts) | full-VM install audits |

Today the base is always Arch (pacstrap). The engine's strata already bootstrap
Debian, Ubuntu and Fedora roots with each distro's own tool, which is the
groundwork for letting a manifest choose its base.

## System Snapshots app

`manifest-center`, a GTK4 app for people who never want to see JSON. The words
"manifest", "sync" and "git" don't appear in it.

- **Snapshots**: save a restore point of your setup, go back to one, or apply
  a setup someone shared. Saving needs no password (a git repo in
  `~/.local/share/manifest-os/snapshots`). Restoring asks once, through
  `pkexec`.
- **Designer**: a tree of your setup (window manager, bar, terminal,
  notifications…) that you drop shareable *segments* onto.
  - A segment knows what it fits, so a bar clock can't land on your window
    manager config.
  - A dropped segment is scanned, previewed, and applied only when you say so,
    after a snapshot.
- **Settings**: a manifest's `settings` block as real controls (sliders,
  switches, dropdowns). Saving re-applies just what changed
  (`manifest reconfigure`).
- **Updates**: the package-version history, with restore and pin.

## The installer and the ISO

The ISO boots straight into **`manifest-gui`**, a GTK4 installer (with the
`manifest-os tui` text installer as the fallback).
- **Easy** mode asks only for a setup, a disk and an account.
- **Advanced** mode adds the filesystem, swap, username and hostname.
- It speaks English, Arabic, Chinese, French, German, Hindi, Italian,
  Japanese, Portuguese, Russian and Spanish.

What an install can do:
- a blank disk, or **alongside Windows** (shrinking it and reusing its EFI
  partition);
- **LUKS** encryption (whole disk or `/home`), **LVM** and **RAID1**;
- swap as none, zram, a file or a partition;
- the NVIDIA proprietary driver, printing, autologin, a root password and
  extra users;
- Wi-Fi, a static IP, a VLAN or a proxy.

`manifest-os provision` is the same install unattended, for automation and CI.
To build the ISO: `cargo build --release --features manifest-os/gui -p manifest-os -p manifest`,
then `sudo ./iso/build.sh` (see [`iso/README.md`](iso/README.md)).

## Sharing manifests (marketplace tooling)

A manifest installs as root, so a shared one is untrusted until reviewed.
[`marketplace/`](marketplace/) has the review pipeline: a static security
scanner (`scan.py` — flags shell hooks, sudoers/SSH/DNS-spoofing/RCE patterns,
untrusted sources), a self-contained web console, and a package-cached VM
boot-test. See [`marketplace/README.md`](marketplace/README.md).

Two auditors keep the bundled examples honest:
[`audit-examples.sh`](https://github.com/thanthal1/manifest/blob/main/scripts/audit-examples.sh) (in the engine) (fast: URL liveness,
package existence, compositor-config validity) and
[`scripts/audit-vms.sh`](scripts/audit-vms.sh) (full VM installs).

## Packaging and updates

Manifest OS's own components are ordinary Arch packages from a signed pacman
repo, so `pacman -Syu` updates them: `manifest-os` (the `manifest` engine CLI
and the `manifest-os` installer CLI), `manifest-os-gui`
(the installer and System Snapshots), `manifest-os-plugins`,
`manifest-os-examples` and `manifest-os-keyring`. See
[`packaging/README.md`](packaging/README.md).

## Building

The engine is a git dependency on [`thanthal1/manifest`](https://github.com/thanthal1/manifest), pinned to a
commit by `Cargo.lock`.

```bash
cargo build --release -p manifest-os -p manifest                         # the two CLIs
cargo build --release --features manifest-os/gui -p manifest-os -p manifest   # + the GTK installer and System Snapshots
cargo update -p manifest                                                  # move to the engine's latest main
```

`-p manifest` builds the engine's own `manifest` binary too: the installer
copies it into every system it installs, and the ISO bakes it in.

### Working on both

Clone the engine next to this repo (`../manifest`, which is also where
`iso/build.sh` looks for its examples and plugins), then build against your
local copy instead of the pinned commit:

```bash
git clone https://github.com/thanthal1/manifest ../manifest
cargo build --config 'patch."https://github.com/thanthal1/manifest".manifest.path="../manifest"'
```

That rewrites `Cargo.lock` to point at the local path. Don't commit that: a plain
`cargo build` puts the pinned commit back. Once your engine change is pushed,
`cargo update -p manifest` moves the pin to it.

## License

MIT
