# Manifest OS — the Bedrock rewrite

> *Declare it. Share it. Deploy it.*

**Manifest OS, rebuilt from an almost empty start on
[Bedrock Linux](https://bedrocklinux.org).** The Arch-based version before it is
kept on the [`arch-reference`](https://github.com/thanthal1/manifest-os/tree/arch-reference)
branch, as a reference for the features that aren't here yet. They come back one
at a time, each one re-examined against the build philosophy below.

Manifest OS is a metadistribution built on [`manifest`](https://github.com/thanthal1/manifest): you pick a
manifest and a distro to build it on (Arch, Debian, Ubuntu, Fedora or openSUSE), and
the installer builds the system it describes. The result is Bedrock
Linux: the installer builds that distro, lets the engine apply the manifest, with its
packages' names there and what it lacks from Arch, then converts the finished system into Bedrock, with that distro as
its first stratum. A manifest's `strata` (Debian, Fedora, Alpine, …)
join it as equals on the first boot, and so does the distro of any package
written like `debian:cowsay`.

```bash
manifest-os provision ./my-setup.json --disk /dev/sda --user ada --password …
```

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
- bringing up the base system the engine runs in (`pacstrap` for Arch, the
  engine's own builder for the others), and the firmware boot order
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

## Where the rewrite is

**Done — the installer** ([`src/installer.rs`](src/installer.rs),
[`src/storage.rs`](src/storage.rs), [`src/bedrock.rs`](src/bedrock.rs),
[`src/plan.rs`](src/plan.rs)):

- two front-ends, the graphical installer and `manifest-os provision`, and one
  install plan: a disk, a manifest and the person's choices
- the finished manifest, choices and answers included, is checked by the
  engine before the disk is touched, wherever it came from, and every package
  it names is looked up
- erase-disk installs on UEFI and BIOS: ext4, btrfs or XFS, with encryption, a
  separate `/home` and a swap partition if wanted
- with btrfs, the default when Manifest OS is alone on a computer with UEFI, the
  boot menu lists the system as it was before each of the last
  five updates: the way back from one that doesn't start. Manifest OS's
  base manifest asks for them (`system.restore_points`), the installer lays out the
  disk that takes, and the engine does the rest
- `pacstrap` a minimal Arch, then write the account, hostname and a default GRUB
  bootloader **into the manifest** and run `manifest install`
- the Bedrock hijack (pinned release, checksum-checked at ISO build time, with
  the fixes in `iso/bedrock/`), then
  the UEFI boot order
- an ISO whose first console starts the graphical installer, falling back to
  a welcome shell showing the `provision` command

**Done — the VM test loop** ([`scripts/vm-test.sh`](scripts/vm-test.sh)): one
command builds the ISO, installs Manifest OS into a QEMU VM unattended, boots the
result and checks that it came up as Bedrock Linux, with the `arch` stratum, the
account and the hostname. It passes on UEFI and BIOS: about 3 minutes for the install
and under a minute for the first boot, plus about 7 for a first ISO build. It prints
how long each install stage took, from the progress events' timestamps. On UEFI
it then boots the disk once more with blank firmware settings, as if it had been
moved to another computer.

The ISO carries the base system's packages (about 700 MiB, with their signatures),
so pacstrap reads them from the ISO and downloads only what has changed on the
mirrors since the ISO was built. That cut the base system from 9 minutes or more
to under 30 seconds, and it spares the mirrors.

```bash
scripts/cache-packages.py       # once, on a good network: fetch what every setup installs
scripts/vm-test.sh              # build everything, test on UEFI
scripts/vm-test.sh --no-build   # reuse the last ISO
scripts/vm-test.sh --no-iso     # the last ISO, with the programs built afresh
scripts/vm-test.sh --bios       # legacy BIOS
scripts/vm-test.sh --storage '{"passphrase":"unlock this disk","swap_gb":2}'
scripts/vm-test.sh --secure-boot --beside windows   # with Secure Boot on, next to a stand-in for Windows
scripts/vm-test.sh --wifi                            # over simulated Wi-Fi, which the new system must join by itself
scripts/vm-test.sh --engine ../manifest   # try an engine change before pushing it
scripts/vm-test.sh --profile    # and what the install was busy with, or waited for
```

[`scripts/desktop-test.py`](scripts/desktop-test.py) then uses an installed
desktop the way a person would: it logs in on the login screen, presses the
screenshot and lock keys, plugs in a USB stick, and runs
[a list of everyday things](scripts/vm-test/desktop-check.sh) that should work,
from the clipboard to opening a PDF.

```bash
scripts/vm-test.sh --keep --manifest ../manifest/examples/sway-pro.json
scripts/desktop-test.py audit-results/vm-test-<time>-uefi sway
```

**Done — the graphical installer's test** ([`scripts/gui-test.py`](scripts/gui-test.py)):
in under a minute and with nothing on this computer at risk, it uses the real
installer with a mouse and a keyboard: every page and kind of question, each
bundled setup, mistakes, no network, no disk, and installs that fail. It uses
System Snapshots too, on a made-up history. It runs in
a sandbox with made-up disks, and checks that `provision` accepts the plan.

**Done — System Snapshots** (`manifest-snapshots`), the installed system's app for
saving the setup, going back to an earlier one, changing the answers to the
setup's questions, and going back to a restore point, on the engine's own history.
[HANDOFF.md](HANDOFF.md#system-snapshots) says how it works and what it doesn't
have yet. It's part of every install with a desktop.

**Next, in order:**

1. **More of the base manifest** (`assets/base.json`, which has the branding and
   Bedrock's boot menu setting, compressed swap, clock sync, SSD trimming,
   NVIDIA's driver, printing and System Snapshots so far), layered under every chosen setup.
2. **The rest of `arch-reference`'s drift, row by row**: autologin and
   network. Each becomes an engine feature, then a line in the
   installer that writes the field. The list is in
   [HANDOFF.md](HANDOFF.md#known-drift-installer-steps-that-should-be-manifest-fields).
3. **The remaining disk feature**: RAID1. It rightly belongs here.
4. **Front-ends**: the GTK installer (`manifest-gui`) installs from start to
   finish. The live ISO opens it on the first console. It has the welcome
   page, the network page (shown only when offline; it joins Wi-Fi through
   iwd), the bundled setups, as the engine describes them, the setup's
   questions (in sections, each asked only when earlier answers match, with
   the time zone, language and keyboard layout), the disk (the whole
   disk, erased, or beside the Windows or Linux on it, which stays; it names
   what will be lost) and its layout (encryption, a separate
   `/home`, a swap partition, ext4, btrfs or XFS), Secure Boot, the account (root is locked; the
   account has sudo), and a review that shows the manifest as it will be
   installed. Then it runs `provision` and follows its progress events to
   a done or failed page. The install log is kept on the installed system
   and copied to any writable USB stick. Next comes the TUI. `arch-reference`'s pages are a
   reference (`git show main:src/bin/manifest-gui/main.rs`), not a port:
   they ran the install in-process. `scripts/vm-screenshot.sh` boots the
   ISO and screenshots the installer, pressing keys, clicking, typing and
   running commands inside the VM in between; with `--keep` the VM stays
   up for more with `--send`.
5. **Packaging, the marketplace**, and the rest of System Snapshots.

The next stretch of work, page by page, with the architecture decisions still
open and the options for each, is in [docs/installer-plan.md](docs/installer-plan.md).
How Manifest OS's own screens look, and why they stay plain, is in
[docs/design.md](docs/design.md). How a front-end runs an install (a JSON plan
in, progress events out) is in [docs/front-ends.md](docs/front-ends.md).

The engine gaps the rewrite has found so far are tracked in
[HANDOFF.md](HANDOFF.md#engine-gaps-found-by-the-rewrite).

## Building

The engine is a git dependency on [`thanthal1/manifest`](https://github.com/thanthal1/manifest), pinned to a
commit by `Cargo.lock`.

```bash
cargo build --release -p manifest-os -p manifest   # the installer and the engine
cargo build --release --features gui -p manifest-os -p manifest   # plus the graphical installer
cargo update -p manifest                           # move to the engine's latest main
```

`-p manifest` builds the engine's own `manifest` binary too. The ISO has it, and
carries it as a pacman package, which the installer puts on every system. To build the
ISO, see [`iso/README.md`](iso/README.md).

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

MIT. Bedrock Linux, which is on the ISO, is GPL-2.0 and is not part of this
repository. The ISO also has other projects' software, each under its own
license. How its source code is published: [iso/README.md](iso/README.md#publishing-an-iso-its-source-code-goes-with-it).
