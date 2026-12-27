# Manifest OS — Handoff

> *Declare it. Share it. Deploy it.*
> Snapshot for picking this project up cold. Last updated 2026-07-25.
> Repo: https://github.com/thanthal1/manifest-os

> **Much of this file still maps the Arch-based version** on the
> [`arch-reference`](https://github.com/thanthal1/manifest-os/tree/arch-reference)
> branch, because that's what the rewrite on `main` ports from. The rewrite's
> own status is in [README.md](README.md#where-the-rewrite-is), and its plan in
> [docs/installer-plan.md](docs/installer-plan.md). The engine gaps
> it has found are below, under [Engine gaps found by the
> rewrite](#engine-gaps-found-by-the-rewrite).

## What this is

**Manifest OS, the metadistribution.** A bootable Arch-derived live ISO whose
installer (a **graphical installer**, a text TUI, or headless
`manifest-os provision`) partitions, bootstraps a base, then runs
`manifest install` inside the new root. Also **System Snapshots**
(`manifest-snapshots`), a desktop app on the installed system to save the setup
and go back to an earlier one, the signed package repo, and the marketplace.

The engine it builds on, **[`manifest`](https://github.com/thanthal1/manifest)**, is its own repository since
2026-12-21: it reads a single `manifest.json` (the source of truth) and makes
the running system, or a mounted root, match it — kernel, repos, packages, a
full desktop, users, config files/snippets, theme, keybindings, wallpaper,
services, dotfiles, bootloader. It knows nothing about disks or installers.
It builds a system on Arch, Debian, Ubuntu, Fedora or openSUSE, as the manifest's `base` says
([The base](#the-base)). Dependencies go one way only: manifest-os → manifest.
Most of the feature notes below are about the engine; its source lives there.

Not a fork of Arch — a derivative distro (like CachyOS/EndeavourOS): archiso +
our package selection + our tools.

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

### One manifest per system

A system has one manifest: the last one applied. The engine keeps it in its
history (`/var/lib/manifest-os/history`, root only, passwords blanked), and
`manifest current` prints it. `diff`, `rollback`, `sync`, `strata add` and
`manifest bedrock` all start from it. Nothing else on the system is *the*
manifest, and nothing new should become it:

| File | What it is |
|---|---|
| `/var/lib/manifest-os/history` | **The manifest**, and every one before it. |
| `/etc/manifest-os/system.json` | A view: a capture of what the machine has now, refreshed after every package change. It can't see files, themes or keybindings. Good for comparing, never for rebuilding. |
| `/etc/manifest-install.json` | Gone. `arch-reference` leaves the staged manifest there and its Settings app reads it. |

What a person changes by hand, an app installed with `pacman` say, isn't in the
manifest until it's saved: `manifest diff` shows it, `manifest snapshot` writes it
into the manifest, and the engine does that by itself before anything that would
overwrite it.

It's kept as its author wrote it, `{{id}}`s and all, with the person's `answers`
beside its questions. `manifest answers color=blue` changes one, and what uses it
follows. So nothing may read `manifest current` as if it were filled in:
`history::current()` gives the filled-in one. Secrets aren't kept, and what needs one
stays as it is on the system until it's given again. The rules are in the engine's
`src/answers.rs`.

What leaves the manifest leaves the system too, where it gives access or runs by
itself: `sudo`, services, printing, `zram`, boot settings. Apps, accounts and files
stay, and `manifest diff` lists them. `sync` never writes apps into the manifest,
unless it's asked to with `--keep-apps`. The rules are in the engine's
`src/leftovers.rs`. An apply is in the history from when it begins, as `unfinished`
until it's done, so one that fails is known and can be undone.

A new field in the manifest has to be classified in the engine's `diff::needs`
(config only, system, or something to install), or it doesn't compile. That's what
decides how much a rollback does.

### System Snapshots

`manifest-snapshots` is a window on that history, and keeps nothing itself. A
snapshot is an entry in it. The app runs `pkexec manifest …` and shows what that
says; the engine's polkit policy lets whoever is at the computer look without a
password, and asks for one to change anything.

- **Snapshots:** what was changed by hand, what's left from an earlier setup,
  whether the last one finished, saving it all under a name, and going back to an
  earlier setup after seeing what that changes.
- **Answers:** what the setup asked and what every install asks, with the answers.
  Changing some shows what that would do, then runs `manifest answers --from -`. The
  answers go through standard input, since a secret can't be an argument. The rows
  are the installer's (`src/form.rs`).
- **Restore Points:** the whole system as it was. See [Restore points](#restore-points).
- **Updates:** holding every package at its version, and going back to the
  versions from before an update.

It's a pacman package of its own, and `assets/base.json` adds it to every setup
with a desktop. It's served from the engine's repository, so to publish a new one
put both packages in one empty folder: `packaging/build-snapshots.sh DIR` here and
`packaging/build.sh DIR` in `manifest`, then `packaging/repo.sh` and
`packaging/publish.sh` there. The repository's list has only what's in that folder.

On a bare window manager the engine starts what asks for a password
(`session::stock_start` there), except on awesome, bspwm, Fluxbox, herbstluftwm,
River, Wayfire and xmonad, whose stock configs leave no way to. There the app can
look but not change anything until a config of your own runs `manifest-session`.

Not ported from `arch-reference`'s app, each for a reason:

| Page | What it needs first |
|---|---|
| Settings (a manifest's `settings` block) | A way for the engine to keep the answers in the recorded manifest. |
| Apply a shared setup | A way to switch setups and keep this system's users, branding and disk settings. |
| Designer (the node-graph config editor) | It writes config files by hand, beside the manifest. It should write `snippets`. |
| Update now | The AUR can't be built as root, which is what the app's commands run as. `manifest update` in a terminal works. |

### NVIDIA

`"system": { "nvidia": "auto" }` in `assets/base.json`, and nothing else here: the
engine reads the card and picks the driver (its README, "NVIDIA cards"). `arch-reference`
asked with a switch and always installed one driver, which cards before the GTX 16
can't use. Someone who wants nouveau says so in their setup.

**Not tried on a real card.** None of the test computers has one. In the VM a setup
pins the fact (`"detect": { "nvidia_driver": "open" }`): the packages, the module
fitting the kernel, changing drivers and falling back to nouveau are tested, a
picture on a screen isn't. The 580 branch's packages were looked up, not installed.

Left out for now: the power setting that lets a Turing laptop's card switch off
(`NVreg_DynamicPowerManagement`), which needs such a laptop to try.

### Known drift: installer steps that should be manifest fields

These `installer.rs` steps run after `manifest install` and set up the installed
system themselves. Each one should become something the manifest declares, with
the installer only writing the field into the staged manifest:

| Step | Should become |
|---|---|
| `create_account`, `create_extra_users`, `configure_root_password` | Done for the account and root: the installer writes the account (with its `full_name`) and a locked root into `users`. Extra users are still to come. |
| `install_nvidia_driver` | Done: the engine's `system.nvidia`. The base manifest says `"auto"`, so a setup with a desktop gets the driver its card takes. See [NVIDIA](#nvidia). |
| `install_printing` | Done: the engine's `system.printing`. The base manifest says `"auto"`, so a setup with a desktop can print. |
| `configure_autologin` | a `login` field |
| `run_post_install_script` | `post_install` |
| `brand_system` (os-release, logo, fastfetch config) | Done: the engine's `branding` block, filled in by the base manifest (`assets/base.json`), which goes under every setup. |
| `enable_emergency_recovery` | Done: the engine opens rescue mode when `users` locks root. |
| `persist_network_config` (static IP) | a `network` block, which the engine doesn't have yet |
| `configure_updates` | Done: the engine is a package of its own, and `repos.custom` names its repository. See [Updates](#updates). |
| `stage_desktop_app` | Done: System Snapshots is a package, and the base manifest asks for it. See [System Snapshots](#system-snapshots). |
| `enable_dual_boot` (os-prober) | Done: the engine's `boot.other_systems`, which the installer sets when another system stays. See [Beside another system](#beside-another-system). |
| `execute`, when an install fails with Secure Boot on: `mokutil --revoke-import` | an engine command that forgets the key it queued. The engine queued it, so it should take it back. |
| `Storage::suggested_filesystem` picks btrfs, and `plan.rs` writes `system.restore_points` to match | Done: the base manifest asks for restore points, and the engine says they need btrfs. See [Restore points](#restore-points). |
| `choose_mirrors`, whose list pacstrap copies to the installed system, a plan's own `mirror` included | a mirrors field, which the engine doesn't have yet. The live system's list is the installer's; the installed one's is the manifest's. |

When you touch one of these, move it into the engine instead of extending it here.

### The base

A manifest's `base` says which distro is underneath: `arch` (when it's left out),
`debian`, `ubuntu`, `fedora` or `opensuse`. The engine does the work (`src/base.rs` there has the names,
`src/apt.rs`, `src/dnf.rs` and `src/zypp.rs` the package managers), and the engine's README says
what each can do. The OS's part:

- **Building it.** Arch's comes from `pacstrap`, the others from the engine's
  `packages::build`, which uses `debootstrap` or `dnf5` (for openSUSE too). The ISO has those and the
  distros' signing keys. Mirrors, the keyring and the ISO's packages are only
  used for Arch, so the others download everything.
- **The engine itself** goes in as the distro's own package: `iso/build.sh` puts a
  `.pkg.tar.zst`, a `.deb` and an `.rpm` on the ISO, all with the same program.
  Only Arch's has a repository to update from. Until there's one for apt, dnf and zypper,
  the engine and System Snapshots don't update on the others, and System
  Snapshots isn't packaged for them.
- **The EFI partition** is at `/boot` on Arch and `/boot/efi` on the others, whose
  package managers want a real filesystem for their kernels. The engine copies
  the kernel that should start to the EFI partition, by the names Arch's have, so
  boot entries and restore points are the same everywhere.
- **The first stratum** is named after the base.
- **An encrypted disk** is written where each one's startup image looks for it:
  `/etc/crypttab.initramfs`, `/etc/crypttab` with `initramfs`, or `/etc/crypttab`
  and a file for dracut (`storage::write_unlock`).
- **Test it** with `scripts/vm-test.sh --base debian`. The packages are kept in
  `audit-results/debian-cache` and so on.

What VM installs have shown to work (2026-12-26), each with its first start and the
fallback loader:

| | UEFI | BIOS | Encrypted | Secure Boot | Sway, login screen, printing |
|---|---|---|---|---|---|
| Arch | yes | yes | yes | yes | yes |
| Debian 13 | yes | yes | yes | yes | yes |
| Ubuntu 26.04 | yes | yes | yes | yes | yes |
| Fedora 45 | yes | yes | yes | yes | yes |
| openSUSE Tumbleweed | yes | yes | yes | yes | yes |

With Secure Boot on, Fedora and openSUSE were also given an older kernel, updated, and
taken back over the kernel that was running, with a restart after each. Ubuntu went to
the packages of an earlier day and back (`repos.snapshot`), kernel and desktop included.
Debian's `sid` was only built and set up in a chroot, not started.

**Look at the desktop, not only at the report.** Those runs didn't log in on the screen.
Doing that later the same day found what the checks had missed: on Debian and Ubuntu
the login screen shared its console with the text login, SDDM had no X server on Ubuntu,
the first login asked for a keyring password everywhere but on Arch, and Ubuntu's
Hyprland can't read our settings. All fixed (Hyprland is refused there), and the VM test
checks the first three. Seen working since, logged in, with a picture taken: Sway on
Debian, niri on Fedora, Plasma on openSUSE and Ubuntu.

On openSUSE the kernel's package says `%post(kernel-default) scriptlet failed` with
Secure Boot on: it wants to register SUSE's certificate with root's password, and root is
locked. The engine signs the kernel with this system's own key, so nothing needs that.

**Choosing it.** The graphical installer asks after the setup (`base_page`), and
`provision` takes `--base` or the plan's `base`. It's the engine that moves a setup
(`src/port.rs` there): Arch's names become the base's, what the base doesn't have comes
from an Arch stratum, and what only Arch can do goes, each with a sentence for the
person. So the installer has no list of what works where. Of the bundled setups:

| | Arch | Debian | Ubuntu | Fedora | openSUSE |
|---|---|---|---|---|---|
| Sway Station, Catppuccin Plasma | yes | yes | yes | yes | yes |
| Niri Scrollable Rice | yes | no Niri | no Niri | yes | yes |
| Tokyo Night August Aurora | yes | no Hyprland | too old a Hyprland | no Hyprland | yes |
| Project AQUA | yes | made for Arch (`"base": "arch"`) | | | |

A name the tables in the engine's `src/base.rs` don't have is looked up in the distro's lists
during the install, and comes from Arch if it isn't there. When a new release of a distro
comes, `cargo test -- --ignored` there checks the tables and these setups against its
lists.

Plasma pins its app store, Discover, in the taskbar. On openSUSE it isn't installed, so
there's an icon with a question mark in that place. Ubuntu has it; Debian and Fedora
weren't looked at.

NVIDIA's own driver, other kernels, Android, Windows apps and Secure Boot with
GRUB are Arch's only, and the engine refuses them elsewhere before the disk is
touched.

**The firmware's boot entry.** `bootctl` believes it's in a container when it's run
from `arch-chroot`, and then makes no entry in the firmware, or one that points
at no disk. The engine makes the entry itself (`boot::firmware_entry`), and the VM
test checks for it. Installs from before 2026-12-26 start through the fallback
loader, which works unless another system owns that.

### How long an install takes

The Sway setup in a VM with 4 GB, with the packages from a server on the same
computer, before and after a round of looking for waste on 2026-12-26:

| Base | Before | After |
|---|---|---|
| Ubuntu | 373 s | 136 s |
| openSUSE | 204 s | 114 s |
| Fedora | 173 s | 96 s |
| Arch | 148 s | 108 s |
| Debian | 415 s | 336 s |

Debian's has about 30 seconds (before) and 170 (after) of waiting for its security
updates, which the test doesn't keep. Without that and other waits for downloads it's
about 385 and 165. One run each, so take a few seconds either way as nothing.

What was slow, and what goes for anything added later:

- **Waiting for the disk.** dpkg and rpm have the disk write out each file before the
  next, 60,000 times on Debian. A system that isn't finished has nothing to lose, so
  while it's made the engine turns those requests into nothing (`src/unsynced.rs`),
  and has everything written out once before the boot loader goes on. The
  installer does it again at the end. Never on a system in use.
- **One thing after another.** The Arch and Alpine strata are built while the
  base's own packages install (`brl::begin`). If that fails, the usual step builds
  them, where its errors are seen.
- **Many small package runs.** What the boot loader needs is installed with
  everything else, and zypper installs all in one transaction.
- **The same thing twice.** With CachyOS's repository, `pacstrap` leaves out the
  firmware that CachyOS's would replace.
- **A downloader of our own.** pacman's gets five packages at a time and leaves a
  mirror that goes quiet. Don't set `XferCommand`: it also waits two seconds
  for each list without a signature. And don't pass `--disable-download-timeout`
  where someone waits for it: with a mirror that goes quiet it never ends.

`scripts/vm-test.sh --profile` shows where the time goes, in ten-second steps: the
processor, the disk, how often it had to write everything out, and which programs ran
or waited. A build of the engine for debugging, which the VM test uses, takes five
seconds longer than a release to read Fedora's package names.

### Secure Boot

The engine's `boot.secure_boot` (`src/secureboot.rs` there explains it): Debian's
shim, signed by Microsoft, starts a boot loader and kernels signed with a key
this computer makes with sbctl. The person approves the key once, on a blue
screen at the first start, with a code. The installer writes the field from the
plan's `secure_boot`, always sets it if Secure Boot is on, and shows the code when
it's done.

- **The ISO** is signed as well (`iso/sign.sh`), with the builder's own key in
  `~/.local/share/manifest-os/iso-key`, made when it's missing. The first time it
  starts with Secure Boot on it says “Verification failed”. Press Enter, then a
  key, and choose “Enroll key from disk”, `MANIFESTOS`, `manifest-os.cer`,
  “Continue”, “Yes”, “Reboot”. So a computer with Secure Boot on asks twice: once
  for the stick, once for the installed system. A lost key only means approving
  the next ISO again.
- **The blue screen forgets the key after ten seconds** unless `mokutil
  --timeout -1` was said first, and then the system doesn't start. The engine
  does; anything else that queues a key must too.
- **GRUB's generation (SBAT).** Shim, or an update of Windows, refuses a GRUB with
  known holes by a number the GRUB itself carries. Arch's says 4, though its 2.16
  has every fix up to 7, so the engine works the number out from the version
  (`GRUB_GENERATIONS`). At the next one, check that the release has the fix before
  adding a line. Arch hasn't been told yet.
- **Shim is pinned** (`DEBS`). The one in use is signed by both Microsoft's 2011
  and 2023 authorities, so older and newer computers take it. Check that when
  updating it: the development laptop only knows 2011.
- **A GRUB update isn't put in place by itself**: the signed copy stays until the
  next `manifest sync`.
- **Everything GRUB loads has to be inside its signed file**: modules
  (`GRUB_MODULES`) and the font, which it only takes from the file's own
  `fonts` folder. One that's missing is an error line at every start, and the VM
  test fails on it.
- **Turning it off:** in the firmware first, then in the manifest. The engine
  refuses the other order, after which nothing would start.
- **Kernels from other strata** are signed by a unit that watches `/boot`. It's
  systemd's: with another init in charge, only pacman's hook is left.

Test: `scripts/vm-test.sh --secure-boot [--beside windows]`, on firmware with
Microsoft's certificates. It types the code on the real blue screen. **No real
computer has tried it yet**, nor an NVIDIA card with it on.

### Restore points

With btrfs, the default on UEFI unless the computer keeps another system (on any
disk: only GRUB can list one), the boot menu lists the system as it was before
each of the last five updates. The engine does it (`system.restore_points`;
`restore.rs` there has the design, its README what a person sees). Ours is the
disk: `src/storage.rs` puts the system in the subvolume `@` with `/home` in
`@home`, leaves `/`'s subvolume out of `fstab`, since the boot entry says which
one it is, and makes the EFI partition 2 GB for the kernels. The base manifest
asks for the points, and btrfs follows from that (`disk::Wanted` in the engine):
a setup with `"restore_points": 0` gets ext4. Where the disk isn't btrfs,
`src/plan.rs` takes the field out, so that the manifest doesn't say there are some.

- Bedrock doesn't mind: its strata are inside the subvolume and go back too.
- A system installed on btrfs before this isn't in a subvolume. The engine says
  so and makes no points there; it takes a new install.
- System Snapshots has a page for them, on systems that make any or have some left:
  make one, delete one, and pick one for the next start (`manifest restore-points
  use`, and `stay` to change one's mind).
- Going back by itself after a start that failed isn't there. systemd-boot can
  count tries.

### Beside another system

The plan's `alongside` keeps what's on the disk (`src/alongside.rs`, whose
header has the rules that keep it safe). Manifest OS goes into free space, or
into room made by shrinking an NTFS, ext4 or btrfs partition, and gets an EFI
partition of its own: Windows's is about 100 MB, too small for our kernels
(`arch-reference` reused it). The other system's partitions are never written to, but the
one that shrinks. UEFI and GPT only. Not with btrfs, whose systemd-boot can't
start anything outside its own EFI partition.

What a person can meet:

- **Refused, with the reason:** Windows hibernated (which "Shut down" does too;
  Restart doesn't), a drive marked for a check, BitLocker, XFS, encrypted or LVM
  Linux, several-disk btrfs, too little room. For BitLocker: shrink the drive in
  Windows's Disk Management, then use the free space.
- **An install that fails** takes its partitions and boot entry away again. The
  room it made stays as free space, and "Try again" goes back to the disk page,
  because the same plan would make the other system smaller a second time.
- **The clock:** beside Windows the installer sets the engine's
  `system.hardware_clock` to `local`.
- **A Windows on another disk** is listed in the boot menu as well. If it starts
  from the disk that's to be erased, the disk page says so.

- **A computer that forgets its boot entries** (a firmware update or a dead
  battery can do that) starts the first EFI partition's system, which is
  Windows. Manifest OS is still there: its entry has to be made again, with
  `efibootmgr` from the live system.

Tests: `scripts/vm-test/disks.sh` (the disk's part, two minutes, no network) and
`scripts/vm-test.sh --beside windows|linux` (a whole install). Windows there is
its partition layout and filesystems, made with the free tools, with a stand-in
for its boot loader. **A real Windows hasn't been tried yet.**

The first try on a real computer, in order:

1. Copy off what only that computer has. On the development laptop that's the
   package signing key (see [Updates](#updates)): without it no update can be
   signed.
2. Secure Boot can be on or off (see [Secure Boot](#secure-boot)). Decide
   before installing Windows: after a change, Windows can ask for its BitLocker
   key.
3. Install Windows. Either let it take the whole disk, or leave part of it
   unallocated: Manifest OS can use free space without touching Windows.
4. In Windows, check that Device encryption (Settings, Privacy & security) is
   off, let updates finish, and choose Restart, not Shut down.
5. Start from the Manifest OS stick and choose "Keep Windows" or "Use the free
   space".
6. Afterwards check that both start from the menu, both show the right time, and
   Windows is still fine after its next update.

### Printing

`"printing": "auto"` in the base manifest: with a desktop, the engine installs
CUPS and what finds printers by itself, and Avahi. Tested in a VM with
`ippeveprinter`, CUPS's own pretend AirPrint printer: an ordinary user sees it
without adding it, and `lp` prints a text file on it. Give it `-n localhost` when
it runs on the machine that prints, or CUPS's requests are refused for their
host name and `lp` hangs. **No real printer has been tried yet.**

### Engine gaps found by the rewrite

Each gap is something the rewrite needed that a manifest can't say yet.
Per the build philosophy, each gets fixed in [`manifest`](https://github.com/thanthal1/manifest),
not worked around here.

| Gap | What happens until it's fixed | What the engine needs |
|---|---|---|
| **The installer's Wi-Fi stays behind.** The network joined on the live system isn't on the installed one. | After the reboot the person joins it again and retypes the password; without a desktop, on the command line. | A way for a manifest to name a Wi-Fi network, with its password kept out of the recorded manifest. |
| **`"desktop": "river"` has no window manager.** River 0.5 is only the compositor; a separate program manages the windows (`man river`), and the recipe installs none. Read in its manual, not tried. | A setup has to bring one and start it from `~/.config/river/init`. | A window manager in the recipe, or River taken out of the list. |

### Updates

`manifest update` updates everything: Arch and the AUR, each stratum, Bedrock
Linux, Flatpak and Android. One that fails doesn't stop the others. Tested in a
VM: a kernel update and the restart after it, a mirror that's down, and a
package signed by somebody else, which is refused.

The engine is updated the same way, because it's a pacman package, `manifest`.
The ISO carries one, built from the commit in `Cargo.lock`, and the installer
installs that with pacman. Never put a loose copy in `/usr/local/bin`: it goes
before the package's and never changes again. The scripts and login files the
engine wrote on a system are renewed with it (`src/renew.rs` there), but for ones
that were changed by hand.

It comes from the release with the tag `repo` on `thanthal1/manifest`, which
`assets/base.json` names under `repos.custom`, so every installed system has
it. An install needs that address to answer, as it does Arch's mirrors.
`manifest-os`'s own `repo` release is a different one: it serves `arch-reference`'s
packages to the systems that have them.

To publish a new version, in `manifest`, with everything committed and pushed:

```bash
packaging/build.sh dist/repo
packaging/repo.sh C2676BE45A69FF26B26A17E94D12AD48AC7466E7 dist/repo
packaging/publish.sh dist/repo
```

The last one waits until GitHub serves the new files. Until then a system set up
before engine r316 can get the new list with the old signature, and pacman there
installs nothing until the next `pacman -Sy`. Later ones don't check the list's
signature (`repos::sig_level`), only the packages'. **Never stop signing the list:**
pacman keeps the old signature and would refuse every later list. Tried in a VM.

Empty `dist/repo` first, or the older packages go up again too. The key was
made on 2026-12-23 and replaces `arch-reference`'s, which signs nothing here. The private
half is never in a repository. If it's lost, installed systems need the new
public key in their manifest before they can update the engine again.

### Packages of one day

A manifest with `repos.snapshot` gets Arch's packages as they were that day, and
`repos.rolling` names the ones that stay at their newest. It's all in the engine
(`src/snapshot.rs`, `src/beside.rs`, and "Packages of one day" in its README). What
the OS does with it: pacstrap installs the base from the same day, through
`manifest::snapshot::conf_for`, and System Snapshots shows the day in place of
“Hold current versions”. The installer doesn't offer it yet, so for now it's a
line in the manifest that's installed.

Tested in a VM: a fresh install, to a later day and back, a rolling package that
needs newer libraries, CachyOS's kernel of that day, and back to the newest.

### A setup on GitHub

A system can follow the repository its setup is from. It's all in the engine
(`src/follow.rs`, `src/merge.rs`, and "A manifest on GitHub" in its README): getting
it, looking for changes, bringing them in beside what the system has of its own.
What the OS does with it:

- The installer takes an address below the list of setups, keeps what it got (so
  what's reviewed is what's installed), and writes the choice as `follow` into the
  manifest: the plan's `follow`, or `provision ADDRESS --follow[=auto]`.
- System Snapshots shows what's new under Updates, installs it, and has the switch
  for doing that by itself.

Tested in a VM: news with a notification, by hand and by itself, a file changed on
both sides, going back, a version that fails halfway and the one that mends it, a
new question, an app from the AUR, pacman at work, and a restart. The notification
was only seen to be sent, by a stand-in for `notify-send`. A private repository
needs a key that root has, and wasn't tried.

Not there: sending what changed on a system back to the repository.

### Found in Bedrock Linux

| In 0.7.31 | Meanwhile |
|---|---|
| `brl remove --disable` is documented but refused: the option list in `brl-remove` leaves it out. `-d` works. | Not sent upstream yet. The engine uses `-d`. |
| `/etc` sometimes fails while something else uses it: `close` says "bad file descriptor", reads get I/O errors, replacing `passwd` fails, and now and then a program reads another file's contents. `src/etcfs/etcfs.c` closes some descriptors twice, and the second takes one that another thread just opened. systemd aborts on such a `close`, which freezes the computer (seen once, during `systemctl daemon-reload`). [Issue 334](https://github.com/bedrocklinux/bedrocklinux-userland/issues/334) reports the ones in `m_opendir` and `m_readdir`. Our [pull request 339](https://github.com/bedrocklinux/bedrocklinux-userland/pull/339) (2026-12-24, branch `etcfs-double-close` of github.com/thanthal1/bedrocklinux-userland) also fixes `m_rename`, which gives more errors. | Fixed on the ISO: `iso/bedrock/etcfs-double-close.patch`. `iso/bedrock/test.sh` shows whether a release still needs it. A later `brl update` to a release without the fix would bring the bug back. |
| `/etc` is slow: reading `/etc/passwd` takes 658 µs, against 2 µs on a plain disk (measured 2026-12-25). Shared files go through two etcfs mounts, and each request reads the caller's groups from `/proc`, even root's. | Fixed on the ISO: `iso/bedrock/etcfs-faster.patch` (50 to 75 µs), and `etcfs-remembers.patch`, with which Linux keeps what can't change unnoticed. Boot time barely changes. The first waits for our [pull request 341](https://github.com/bedrocklinux/bedrocklinux-userland/pull/341), which builds on 339. The second is not sent upstream yet. |
| What one distro has for another (fonts, icons, menu entries, man pages under `/bedrock/cross`) is about 30 times slower to read than the file itself, every time (measured 2026-12-25): crossfs opens the file again for each piece, and drops what Linux had cached at each open. A distro's own programs mostly use their own files, so it's apps from another one that notice. | Fixed on the ISO: `iso/bedrock/crossfs-faster.patch`. A font 548 and 30 µs, all icons 174 and 62 ms, with the same contents. Not sent upstream yet. |
| Every program starts slower, also a distro's own: `true` takes 720 µs on this laptop against 250 without Bedrock (measured 2026-12-25). Starting one takes ten requests to etcfs and crossfs, for `ld.so.preload`, `ld.so.cache` and the name in `/bedrock/cross/pin/bin`. | Fixed on the ISO: `etcfs-remembers.patch` and `crossfs-start-programs.patch`. Two requests are left and it takes 300 µs. For another distro's program, what `bouncer` and `strat` add went from 263 to 116 µs, with `strat-without-libcap.patch`. The crossfs part needs Linux 6.16. Not sent upstream yet. |
| crossfs loses a line of its configuration if Linux splits it one or two characters before its end. Here `/usr/local/sbin/poweroff` was missing; which line it hits depends on the length of the others. | Fixed on the ISO: `crossfs-split-commands.patch`. Waits for our [pull request 343](https://github.com/bedrocklinux/bedrocklinux-userland/pull/343) (2026-12-25, branch `crossfs-split-commands`), which has the same change on their current code. |
| Fonts that a stratum adds may stay unseen until `fc-cache -f`. A folder in `/bedrock/cross` made of several strata's has the first one's date, so fontconfig, which had made its list before, doesn't look again (seen 2026-12-26 on Ubuntu, with a font from Arch). | Fixed on the ISO: `crossfs-tells-when-folders-change.patch`. Not sent upstream yet. |
| `ls -l` fails for every symlink in `/etc` with "Too many levels of symbolic links". | Fixed on the ISO: `etcfs-symlink-attributes.patch`. Not sent upstream yet. |
| Starting up is slow in Bedrock's part: 1.5 to 1.9 s with three strata, and about 6600 programs started (measured in a VM, 2026-12-25). Before enabling a stratum it checks each process on the system, one program each, six times: a quarter of a second for each stratum. `brl-repair`, `brl-enable` and `brl-apply` read all of `bedrock.conf` again for each setting. | Fixed on the ISO: `iso/bedrock/start-and-login-faster.patch`. 0.8 s and 3300 programs, with the same mounts and settings. Waits for our [pull request 342](https://github.com/bedrocklinux/bedrocklinux-userland/pull/342). `start-scripts-faster.patch` takes that to 0.5 s and 1700 programs (not sent upstream yet), and the repairing that `bedrock-fix-mounts.service` does once more from 0.53 s to 0.24. |
| A login shell takes 45 ms in bash and 79 ms in zsh, against 16 ms without Bedrock's part: it runs every stratum's `/etc/profile`, its own a second time, and zsh does it all twice. | Fixed on the ISO by the same patch: 22 and 38 ms, with the same environment. What's left is mostly Arch's own `/etc/profile`, `debuginfod.sh` above all. `start-login-without-subshells.patch` takes off another fifth, and half in fish (not sent upstream yet). |
| The installer refuses btrfs if anything in `/boot` has "grub" in its name. With Secure Boot, shim only starts a file called `grubx64.efi`, which for us is systemd-boot. | Not sent upstream yet. `iso/bedrock/shim-is-not-grub.patch` has it look inside. Until 2026-12-24 btrfs with Secure Boot couldn't be installed. |
| `/etc/localtime` links to `/bedrock/run/localtime`, which names no zone. systemd and libstdc++ read the name from that link, so `timedatectl` showed none and C++ programs, waybar's clock among them, used UTC. [Issue 161](https://github.com/bedrocklinux/bedrocklinux-userland/issues/161) reports it. | Fixed on the ISO: `iso/bedrock/localtime-names-the-zone.patch` links each stratum to its own zone file if it has one. Sent upstream as [pull request 340](https://github.com/bedrocklinux/bedrocklinux-userland/pull/340) (2026-12-25, branch `localtime-names-the-zone` of github.com/thanthal1/bedrocklinux-userland). A system installed before 2026-12-25 doesn't have it. |
| `timedatectl set-timezone` looks like it worked and doesn't change the clock: Bedrock puts its own `/etc/localtime` link back. | Not sent upstream yet. `manifest` sets the zone in `bedrock.conf`, which works, and `manifest answers` can change it where a setup asks. |
| `brl fetch` checks checksums against an index it never verifies, and Debian's comes over HTTP. | Not sent upstream yet. The engine builds what it can itself, with signatures checked, and warns before a fetch. |

## Repo layout

```
src/                     crate `manifest-os`, lib `manifest_os`
  main.rs                `manifest-os` CLI: tui / provision (these were `manifest` subcommands)
  installer.rs           the disk EXECUTOR: partition->format->mount->pacstrap->manifest install
  probe.rs               InstallPlan + disk/network/manifest/existing-OS probing (shared by TUI+GUI)
  tui.rs                 the Ratatui guided installer
  bin/manifest-gui/      GTK4 graphical installer (feature `gui`) — i18n catalogs in i18n/
  bin/manifest-snapshots/  System Snapshots, for the installed system (feature `gui`)
  ui.rs                  what the two apps share
  form.rs                a setup's questions as rows, for both apps
assets/                  the logo and the base manifest
iso/
  manifest-os/           archiso profile (derived from releng, rebranded)
  build.sh               bakes binaries + the engine's examples/plugins (from ../manifest or MANIFEST_SRC), fixes CRLF + mangled symlinks, runs mkarchiso
packaging/               signed pacman repo: split PKGBUILD, keyring, sign/publish scripts
marketplace/             submission-review tooling (scanner + web UI + boot-test + cache) — see its README
scripts/
  audit-vms.sh           full unattended VM installs of every example (deep, slow)
  boot-flagships.sh check-manifest.sh   flagship boot runs / marketplace submission check
dist/                    build artifacts (gitignored): ISOs + screenshots
```

The engine repo ([`thanthal1/manifest`](https://github.com/thanthal1/manifest)) holds `src/` (manifest.rs,
install.rs, pacman.rs, strata.rs, desktop.rs, … — one module per manifest
block), `examples/` (the 4 flagship desktops + `reference/`), `plugins/`,
`data/alpm-hooks/`, `assets/sddm-theme/`, `docs/strata-design.md`,
`docker/Dockerfile` and `scripts/audit-examples.sh`.

Four binaries: **`manifest`** (the engine's CLI, built here with `-p manifest`)
and **`manifest-os`** (the installer CLI), always; **`manifest-gui`** and
**`manifest-snapshots`** need `--features manifest-os/gui` (the ISO build compiles
with it):

```bash
cargo build --release --features manifest-os/gui -p manifest-os -p manifest
```

Where the two repos touch: `Cargo.lock` pins the engine's commit (bump with
`cargo update -p manifest`); the installer copies the `manifest` binary from
next to its own into the new root; `iso/build.sh` reads the engine's examples
and plugins from a checkout of it; the PKGBUILD takes the engine's hooks,
plugins and examples from cargo's checkout of the pinned commit. To build
against a local engine checkout, see README.md ("Working on both").

## The manifest (what a JSON can declare)

`system`, `repos`, `packages`, `services`, `dotfiles` (one repo or a list, with
`subdir`/`into` retargeting), `desktop` + `display_manager`, `boot`, `users`,
`files`, `snippets`, `flatpak`, `defaults`, `wallpaper`, `keybindings`,
`gestures` (touchpad — native-first, else auto-installed libinput-gestures), `theme`,
`display` (HiDPI `scale`), `login` (greeter theme — bundled SDDM theme styled by
`accent`/`background`/…, or select another; tuigreet colours),
`strata` (foreign-distro binary access — see below), `android` (Android apps via
Waydroid), and `pre_install`/`post_install` (the escape hatch —
everything else is declarative). Plus the **adaptive** layer: `variables` +
`survey`/`settings` questions (`{{token}}` substitution), auto-detected `detect`
facts (gpu/cpu/virt/is_vm/firmware/scale), and `when`-gated `conditional`
overlays + `conditional_packages`. Plus **plugins**: `docker`/`tailscale`/etc.
blocks that a plugin (bundled in `plugins/`, or inline in the manifest's own
`plugins` array) expands into core primitives before parsing — the core never
learns what they mean. Schema: [`src/manifest.rs`](https://github.com/thanthal1/manifest/blob/main/src/manifest.rs); facts/
conditions engine: [`src/conditions.rs`](https://github.com/thanthal1/manifest/blob/main/src/conditions.rs); plugin expander:
[`src/plugins.rs`](https://github.com/thanthal1/manifest/blob/main/src/plugins.rs); complete example:
[`examples/tokyonight-aurora.json`](https://github.com/thanthal1/manifest/blob/main/examples/tokyonight-aurora.json).

## Foreign software — run non-Arch apps beside pacman

Full design: [`docs/strata-design.md`](https://github.com/thanthal1/manifest/blob/main/docs/strata-design.md). Shipped in the
`manifest-os` package (`pacman -Syu`).

- **Strata** (`strata` block / `manifest strata add <distro>`): a full
  **Debian/Ubuntu/Fedora/Alpine** rootfs under `/strata/<name>`, *never booted* —
  entered via a private-mount-namespace chroot, with per-binary **shims** on the
  host PATH so an `apt`-installed and a `pacman`-installed binary run from one
  shell. CLI + TUI (host terminfo bound) + **GUI** foreign apps; `apt`/`dnf`/`apk`
  install **auto-exposes** binaries + mirrors their `.desktop` to the menu; GUI
  apps launch one-click passwordless (scoped sudoers). **Command-not-found**:
  typing `apt`/`dnf`/`apk` (or `paru`, or `waydroid`) offers to set it up. And
  **open-to-install**: double-click a `.deb`/`.rpm` → `strata-install` puts it in
  the matching stratum. **On Bedrock Linux** the same block makes real Bedrock
  strata instead, with no shims (the engine's `src/brl.rs`). A package can name
  its distro (`debian:cowsay`), which makes the stratum when none is declared.
- **Android** (`android` block / `manifest android`): Android apps via **Waydroid**
  (a container on the host kernel, not a VM). **Lazy lifecycle** — nothing runs at
  boot; `waydroid-launch` brings it up on first app launch and a `waydroid-idle`
  timer stops it after `idle_minutes` (default 45) unused. `android-install
  <apk|.apkm|.apks|.xapk|fdroid-id>` installs single APKs, **split bundles**, or
  F-Droid ids; bundles/`.apk*` also **open-to-install**. F-Droid ships in-container.
- **Windows — wine tier** (`windows` block / `windows-install <file.exe>`): a
  per-app `WINEPREFIX`, winetricks verbs, and a `.desktop` launcher. A
  compatibility oracle (`src/wincompat.rs`) scans the installer's bytes for
  markers (kernel anti-cheat, dongles, MSIX) and only *blocks* on marker
  evidence, never on a fuzzy name match — when it is unsure it asks. Wine is
  installed on first use, not at install time. **Works: Notepad++ on real HW.**
- **Windows — VM tier** (`windows.vm` / `manifest windows-vm`): a real Windows in
  a container (dockur/windows, downloaded from Microsoft unattended) with apps
  painted onto the desktop over FreeRDP — by default in a **kiosk session**
  (one connection, our stub as the session's shell, so no taskbar and no
  per-window X clients; §21), falling back to **WinApps** RemoteApp. Same lazy
  lifecycle as Android. Declining Wine offers this instead. **See the section
  below — this tier has sharp edges that cost five release cycles.**
- **`manifest update`**: one command updates the host (repos + AUR), every stratum
  via its own package manager, Flatpak, and the Waydroid image.

### The Windows VM tier — read this before touching it

Everything here was learned by failing on real hardware. Each item silently
produces "the window didn't open", so none of them are guessable from a log.

1. **WinApps hardcodes two things** (`bin/winapps`, not configurable):
   `readonly CONTAINER_NAME="WinApps"` and
   `readonly COMPOSE_PATH="${HOME}/.config/winapps/compose.yaml"`. Our container
   must be *named* `WinApps` and the compose must *also* live at that path, or it
   exits `no such object: WinApps` before it ever reaches RDP.
2. **Volumes must be absolute.** The same compose file lives in two directories
   now; `./storage` would resolve against each one — two disks, two Windows
   installs, neither the one the user set up.
3. **The guest must allow RemoteApp.** Windows refuses to run an arbitrary
   program as a RemoteApp unless `TSAppAllowList\fDisabledAllowList=1`. WinApps'
   `oem/RDPApps.reg` sets it, applied by dockur running `C:\OEM\install.bat`
   **during Windows setup**. A guest installed without it can never run one and
   *cannot be repaired* — there is no re-running setup. `windows-vm-run` detects
   this (a `.remoteapp-enabled` stamp) and offers an unattended reinstall.
4. **Their `oem/` files are GPL-3.0.** They are copied **at runtime** from the
   user's clone into the oem mount — never into this MIT tree. Our debloat step
   *appends to* their `install.bat` rather than replacing it (dockur runs exactly
   one, and theirs is the one that matters).
5. **RDP's alternate shell (`/shell:`) was a dead end, and stopped being one —
   see §21.** It was banned for five releases because dockur signed the user in
   at the console: client editions are single-session, so an RDP connect *took
   over* that session instead of creating one, the alternate shell was ignored,
   and you got a plain Windows desktop that also looks "successful" to any
   duration check. **§20 removed the premise** — the console sits at a lock
   screen now, so our connect is what *creates* the session, and a created
   session honours its alternate shell. It is the default launch path as of
   §21. The failure mode is unchanged and still silent, so the ban was replaced
   by *proof*, not by trust.
6. **WinApps discards FreeRDP's output** (`$FREERDP_COMMAND … &>/dev/null &`), so
   a failed launch leaves nothing to read. `FREERDP_COMMAND` points at a
   generated `manifest-freerdp` wrapper that keeps stderr in
   `~/.local/state/windows-vm-freerdp.log`. Three rounds of guessing were the
   direct cost of not having this.
7. **`winapps manual` blocks** on `wait $FREERDP_PID`, so an instant return means
   FreeRDP died on the spot. Exit status alone proves nothing — it is 0 either
   way.
8. **A portable `.exe` installs nothing** (Rufus, for one), so an app scan finds
   nothing by construction. When no new app is detected we write a `.desktop` for
   the transferred file itself. And detection matches `.desktop` **content**, not
   filename: WinApps writes `<exe>.desktop` with no prefix of its own.
9. **`dk()` must never use interactive `sudo`.** These scripts are what launchers
   Exec, and a launcher has no TTY — the prompt hangs forever showing nothing
   (the same trap Waydroid's launchers hit). `sudo -n` + `notify-send`; a test
   walks the generated scripts and fails on any interactive sudo.
10. **The same goes for `manifest windows-vm` itself.** `windows-vm-run` re-enters
    it to heal a half-finished setup, from that same TTY-less launcher. It now
    asks for root only when a package, service or group actually *changes* —
    `pacman -S --needed` is a no-op but still prompts, and that alone aborted
    the whole setup with "sudo: a terminal is required".
11. **Nothing here is checked by `sh -n` unless you make it.** The release loop
    pipes `manifest __script <name>` through `sh -n`, which only covers what
    `__script` exposes — the inline `ctx.shell()` fragments in `setup()` were
    checked by nothing, and one of them (`then : fi`, where `fi` parses as an
    argument to `:`) was a **parse error that aborted setup for every user with
    debloat on**, one step before `compose.yaml` is written. Every fragment is a
    pure function with an `sh -n` test now. Keep it that way.
12. **The guest's password cannot be changed from out here.** It is written into
    Windows while it installs, so regenerating one on a re-run doesn't rotate
    anything — it locks you out of the guest you have, and FreeRDP's only symptom
    is `ERRCONNECT_CONNECT_TRANSPORT_FAILED` / connection reset, which reads like
    a network fault. An existing compose's password is reused.
13. **`storage/` is `root:root`** — dockur creates it. A plain `rm -rf` from the
    user removes *nothing*, and with the error swallowed a "reinstall" boots the
    very same Windows 40 minutes later. Wipe it with the privilege that made it
    (`docker run -v …:/wipe`), and check the result before claiming anything.
14. **A guest without `RDPApps.reg` does not refuse the launch — it serves the
    console session.** Verified on real hardware, with a screenshot: you get a
    full Windows desktop carrying an *"Another user is signed in"* prompt
    (dockur is already signed in there), and it sits on screen indefinitely, so
    the 5-second duration check reads it as a **successful launch**. This is the
    alternate-shell trap (#5) arrived at from the other side. The attempt is
    therefore *gated* on `.remoteapp-enabled` — never attempt what the guest
    cannot do, or you get a false success, a stray desktop, and a launcher for
    an app nobody installed.
15. **dockur accepts a custom answer file** at `$STORAGE/custom.xml` (also
    `/custom.xml`, `/run/assets/custom.xml` — see its `run/answer.sh`). Its stock
    `win11x64.xml` autologons with `LogonCount 65432`.
16. **It takes THREE things at once, which is why no single fix ever showed
    progress.** This is the answer to the question that was open for five
    releases, and the tier works now — verified end to end, screenshotted:
    a borderless RemoteApp window tiled by Hyprland as a native client, with no
    Windows desktop anywhere.
    1. **`RDPApps.reg`** (`fDisabledAllowList=1`) — permission to run an
       arbitrary program as a RemoteApp. Necessary, and on its own it changes
       *nothing*; a guest with it still just serves the desktop.
    2. **Automatic sign-in off** (§20). Windows client editions are
       **single-session** and dockur autologons the same user at the console, so
       the request collides with the session that already exists: you get the
       desktop plus *"Another user is signed in"*, then `ERRINFO_LOGOFF_BY_USER`
       ~30 s later when nobody answers. Permission was never the whole story —
       a *free session* is.
    3. **Reach the file by `Z:`, not `\\tsclient\home`.** `\\tsclient` exists
       only if the **client** enables drive redirection, and we do not pass
       `+home-drive`, so that path doesn't resolve, the app never starts, and no
       window is created. `Z:` is dockur's `/shared` mount — always there.
       **`windows-vm-run` tries `Z:` first, and that order is load-bearing:**
       the failing `\\tsclient` attempt still holds the connection ~20 s, which
       the duration check reads as success, so the working path is never
       reached.
17. **Do not trust `windows.boot` as "installed".** dockur writes it from
    `markWindowsBooted`, called only out of `finish()` — i.e. on container
    **shutdown**. It is absent for the entire life of a guest that has never
    been stopped, so gating anything on it (the idle watchdog, say) disables
    that thing permanently.
18. **There is no cheap "is Windows installing?" signal — stop looking for one.**
    Three were tried for the idle watchdog and two shipped broken in opposite
    directions: the activity file alone (killed an install 16 min in),
    `windows.boot` (§17, always absent → watchdog disabled for good), and
    `nc -z 127.0.0.1 3389` (**always true** — docker publishes the port when the
    *container* starts, so it answers for the whole 40 min Windows installs).
    The answerable question is *"has anything **used** this VM since it
    started?"* — local, always knowable, and false during an install by
    construction. `should_stop()` is a shell function precisely so a test can
    drive it with fabricated clocks; both broken versions pass every structural
    assertion and fail that table.
19. **To know whether Windows is really serving RDP, make it prove it.** Send an
    X.224 Connection Request; a real RDP server replies with a Connection
    Confirm (`03 00 …`), docker's proxy accepts and returns nothing. That is the
    only dependable readiness check here — the image may report no healthcheck
    at all. `windows-vm-run`'s `rdp_ready()` does this.
20. **Windows' automatic sign-in has to be off** (§16). Appended to the
    `C:\OEM\install.bat` we already write — `AutoAdminLogon=0`, and delete
    `DefaultPassword` + `AutoLogonCount` (dockur sets `LogonCount` 65432). It
    runs as a **FirstLogonCommand**, i.e. inside the session it disables, so it
    takes effect on the guest's *next* boot: the first restart after
    installation is what frees the console. Cost: `http://localhost:8006` lands
    on a lock screen, so setup says why.
21. **The kiosk session is the default launch path; RemoteApp is the fallback.**
    RemoteApp is per-window by construction — RAIL surfaces every guest
    top-level as its own X client — so the *host* compositor ends up owning a
    set of windows it cannot relate to each other. That is the whole of the
    fragility: a file dialog or a sign-in browser arrives as a new client and
    takes a tile over whatever you were using, and `float_windows` is a 24-second
    poll racing window creation to undo it. It is also why `Chromium renders
    blank` and why Firefox-family doorhangers arrive as blank 1920x1091
    transients (§ the Waterfox note in the source) — those are FreeRDP RAIL
    bugs, reachable only through RAIL.

    The kiosk path connects **once**, with `/shell:` naming a PowerShell stub
    (`KIOSK_SHELL_PS1`) as the session's shell. No explorer means no taskbar, no
    Start menu, no desktop icons — nothing was started. The app runs maximized
    inside that session and every further window it opens is composited *by the
    guest*, so Linux sees exactly one client that never changes count, and
    `/dynamic-resolution` makes resizing it resize the guest.

    Things that are not obvious and cost something to rediscover:
    - **The stub proves it ran; nothing else can.** Windows ignores `/shell:`
      whenever the session already exists and serves an ordinary desktop, which
      passes a duration check, an exit status *and* FreeRDP's log identically —
      §5's trap, arrived at from the third side. The stub therefore touches
      `Z:\.manifest-shell-alive`; `kiosk_launch` deletes it, connects, and waits
      for it to come back. **Do not remove that check to simplify the function.**
    - **The heartbeat is periodic, not write-once.** A *reconnect* to a session
      the stub is already running has to prove itself too, and there is no
      second first-run to be had.
    - **A guest is only condemned on a live connection.** FreeRDP dying outright
      says nothing about the shell (the VM may still be booting), so only "still
      connected, no heartbeat" writes `.kiosk-unsupported`. Stamping on any
      failure permanently demotes a guest for having been slow once. The stamp
      is cleared on reinstall, and by `setup_oem_step` — it records what one
      *particular* Windows could not do.
    - **Several apps, one session.** Client editions still allow one interactive
      session, so a second launch must not open a second connection — it would
      take the session away from the first app. Instead it writes the path to
      `Z:\.manifest-launch`, which the stub is already polling, and raises the
      existing window. The stub *renames* the queue file before reading it, so
      the file disappearing is also how the host knows that session is alive and
      consuming; if it doesn't disappear, that session is gone however healthy
      its pid looks.
    - **Both launch paths block.** On a second launch the window belongs to
      another `windows-vm-run`, so `wait` is unavailable and it polls instead.
      Returning as soon as the app *started* would run the caller's "what did it
      install?" step against an installer still on its first page, and announce
      that the user's installer had closed while they were looking at it.
    - **Everything lives at the root of `Z:`.** The guest lists
      `Z:\Windows Transfer` stale — a file written from Linux a moment ago reads
      as "does not exist", which is why the app enumerator passes its script
      `-EncodedCommand`. Root-level files opened by exact path are the one shape
      of this shown to work here (the disk-grow script runs that way). A stub
      written to the subdirectory yields a session with **no shell at all**.
    - **A session whose app never started looks exactly like one whose app was
      quit** — it idles out in 30 s and closes cleanly either way. So the stub
      writes `Z:\.manifest-shell-error` when `Start-Process` throws, and
      `kiosk_launch` returns 1 on finding it. Without that, `windows-vm-run`
      reads the clean close as "the installer ran and was closed" and writes a
      launcher for an app the guest never managed to start.
    - **Escape hatch:** `MANIFEST_WINVM_MODE=remoteapp windows-vm-run …` forces
      the old path, for comparing the two without a rebuild.
    - **The stub is not fully syntax-checked.** There is no PowerShell on the dev
      host, same as `debloat.ps1` and `manifest-browser.ps1`. What exists is a
      *balance* smoke test over every generated PowerShell — depth returns to zero
      and never goes negative, for both `{}` and `()`. That is §11's `then : fi`
      in the other language, and it matters most here because this script is the
      session's shell: a parse error is a session with nothing in it. It is not a
      parser. It works because the only braces inside string literals are `-f`
      placeholders (`"{0}`t{1}"`), which balance; a literal unmatched brace in a
      string would need a real one.
22. **The dev box runs niri, and every window-management branch missed it.**
    `float_windows` tests `HYPRLAND_INSTANCE_SIGNATURE`, `SWAYSOCK`, `I3SOCK`,
    then `wmctrl` — niri sets none of the three, and `wmctrl` is X11-only and
    not installed — so it hit its `else break` on the *first* pass and did
    nothing at all. Silently: the loop just exits. Any RemoteApp launch made on
    this machine has therefore had **zero** window management, which is a large
    part of what "it breaks when windows pop in front" actually was here. Worth
    remembering before attributing the next layout problem to RAIL.

    **`float_windows` is now gone entirely, and should not come back.** Floating
    was the wrong call — it existed because Hyprland once stretched a small
    dialog to a full tile, but tiling these windows behaves better in practice.
    The loop was also its own bug: it re-issued float+focus for *every* matching
    window on *every* pass, so a session surfacing a dozen windows got well over
    a hundred focus dispatches across 24 s — from the user's side,
    indistinguishable from windows spawning and stealing focus by themselves.

    `niri_ids` survives for `kiosk_raise`, because **niri has no class
    selector**: unlike hyprctl, swaymsg and i3-msg, every action it exposes
    takes `--id`, so the window is looked up by App ID first (`niri msg
    windows`, parsed with awk — no `jq` on the box). Verified against a live
    window, not assumed. Note a kiosk session is an ordinary desktop client
    FreeRDP names `xfreerdp` / `FreeRDP:<host>` — never `RAIL:<hex>`.
22a. **No X server means no window, and it looks identical to a failed launch.**
    `xfreerdp3` is an **X11** client. On niri, XWayland is a separate service
    (`xwayland-satellite`) that ships **disabled**, and when it is not running an
    app launch produces no window at all — the user sees their desktop
    background and reports "it just refuses". Two traps: the stale
    `/tmp/.X11-unix/X0` socket **outlives** the server, so checking for the
    socket proves nothing (`pgrep -x Xwayland` is the real test), and the
    failure is completely silent because a launcher has no terminal.
    `manifest-freerdp` now checks, prefers `sdl-freerdp3` when there is no X,
    and `notify-send`s the fix rather than dying quietly.

    Unblock: `systemctl --user enable --now xwayland-satellite`.
22b. **The FreeRDP log used to truncate to EMPTY at 256 KB, and destroyed
    evidence mid-investigation.** A kiosk launch was being diagnosed; the log
    rolled; `grep -c 'shell:powershell'` then returned 0 and was briefly taken as
    proof the kiosk path had never run — when in fact the entry had simply been
    erased. It now keeps the most recent 256 KB of a 512 KB cap. **Any log a
    diagnosis depends on must never be emptied**, only trimmed.
22bb. **Most of the cmd-window spam and every "another user is signed in" prompt
    was `manifest windows-vm --link`, which we called after every launch.**
    `--link` runs WinApps' `setup.sh`, and that opens **its own `/cert:tofu`
    connection** and executes `installed.bat` in a **visible cmd window**. Caught
    in the act — `pgrep` during a complaint showed:

    ```
    xfreerdp3 … /cert:tofu … +home-drive /app:program:cmd.exe,cmd:/C \\tsclient\home\.local\share\winapps\installed.bat
    ```

    So an ordinary launch made three connections into a guest that allows one
    session: the app, the Start Menu scan, and this. The second and third are
    what produced the dual-connection prompt and the retry-to-get-it-to-appear
    behaviour. `--link` only ever wrote entries for apps in WinApps' hardcoded
    catalog, which the direct Start Menu scan supersedes — it cost a connection
    and two windows to add nothing. **Never re-add it to the launch path**; a
    test pins that.

    A launch of something already installed now also skips the post-launch scan
    entirely (`INGUEST=1` → exit). An app already in the guest cannot have
    installed itself, and it is not a portable `.exe` in Windows Transfer — so
    the scan was two more windows and another connection for a question with no
    possible answer. It also fixes a real bug: that path used to write a bogus
    "portable app" launcher pointing into `Windows Transfer` for apps that were
    never there.
22c. **The "window spam" on opening an app is RAIL surfacing the whole desktop,
    and no client-side rule can fix it.** RAIL surfaces every top-level window in
    the *session*, and on the RemoteApp path explorer.exe is running behind the
    RemoteApp — so a connect surfaces the desktop with it. Measured in
    `windows-vm-freerdp.log`: **31–111 `xf_rail_monitored_desktop` events and 7
    tray icons per connection.** Not running a shell in the session is the fix,
    which is what the kiosk path is.
22d. **A stamp from an abandoned experiment silently disabled the kiosk path for
    two days.** `.kiosk-unsupported` was found dated *2026-07-28 02:42*,
    alongside a 2791-byte `~/.manifest-shell.ps1` — an earlier, uncommitted
    attempt at the same idea. It predated the shipped kiosk code by two days and
    gated it out completely: `grep -c 'shell:powershell'` over the FreeRDP log
    returned **0**, so the feature had never once executed while appearing to be
    live.

    The stamp now carries a **reason** (`no-heartbeat`) and the gate greps for
    it, so an empty or foreign file counts as absent and the path is retried.
    Both directions are behaviour-tested. **General rule this re-teaches:** a
    marker file whose meaning is "existence" cannot distinguish *its own* writer
    from anyone else's, and the failure mode is silence — the feature simply
    never runs, and every test still passes.
23. **The console windows that flashed up after every launch were the app scan.**
    `enum_apps_step` runs its enumerator as a RemoteApp — `/app:program:cmd.exe,
    cmd:/C powershell …` — so RAIL surfaced a **cmd console and then a PowerShell
    console** as real windows, every time an app closed, plus whatever
    `manifest windows-vm --link` opened to do the same job worse.

    On the kiosk path there is no round trip at all now: the stub ends every
    session by writing `Z:\.manifest-apps.tsv` itself, from inside the session,
    already hidden — and that is exactly the right moment, because the app has
    closed so anything it installed is on disk. `windows-vm-run` then calls
    `manifest __winvm-apps --from-share`, which only turns that file into
    launchers. `--link` is skipped with it: it writes entries solely for apps in
    WinApps' own hardcoded catalog, which the scan supersedes.

    The RemoteApp fallback still uses the RDP one-shot, unchanged. The two
    remaining one-shots (`GUEST_POLICY_CMD`, disk-grow) still flash consoles but
    fire **once per guest** and once per size change — and they are on verified
    paths (§16.3), so leave them be unless there is a reason.
24. **Why launching two apps from Linux breaks, while an app opening another app
    does not.** Reported as "opening multiple apps breaks things sometimes, which
    is odd, because Inventor opening Waterfox to sign in is fine". Both halves are
    true and the difference is structural:
    - **Inventor → Waterfox** happens *inside the guest*. No new RDP connection —
      the already-connected client is simply told about a new window. One session,
      one connection, nothing to contend for.
    - **Two `windows-vm-run` launches** on the RemoteApp path are two RDP
      connections. Windows client editions allow **one** interactive session, so
      the second does not add a window: it *takes the session* from the first.

    The evidence is in `~/.local/state/windows-vm-freerdp.log`: 20 FreeRDP
    processes over three minutes with routinely overlapping lifetimes, nine
    ending `ERRINFO_LOGOFF_BY_USER` — the same code §16.2 identifies as session
    contention. A useful trap while reading it: a connection with no `rail` lines
    is **not** a desktop session, it is a RAIL launch that died before window
    negotiation. Classifying on that mistakenly makes it look like something else
    is opening plain desktops.

    **And one collision became a cascade, through our own code.** `run_wa`
    retried under `sg docker` on *any* non-zero exit. `winapps manual` blocks on
    `wait $FREERDP_PID` (§7), so a launch that Windows logged off exits non-zero
    too — and the retry then opened a *second* connection while the first was
    still dying. That is the pair of connections **261 ms apart** in the log:
    far too fast to be a person clicking twice. The retry is now gated on the
    failure actually looking like the docker-group problem it exists for, and
    both branches are behaviour-tested, not just asserted on.

    The RemoteApp path also takes a **single-flight claim** (`.rail.pid`) for the
    length of a launch, so a second one refuses with an explanation instead of
    stealing the session. Released before the "what got installed?" step, which
    can run for a while; `rail_busy` checks the pid is alive rather than that the
    file exists, so a crash cannot wedge it.

    **The kiosk session has none of this by construction** — a second launch goes
    through the queue the resident stub is already polling, which is precisely
    what Inventor-starting-Waterfox does. Generalising that is the fix; the
    single-flight claim is damage control for the fallback.
25. **Debloat covers more than apps now.** Added: the third-party preinstall
    stubs (Spotify/Netflix/TikTok/… — matched by *wildcard*, since their package
    names are vendor-specific and region-dependent, so the exact-name list cannot
    catch them), OneDrive, Paint 3D / 3D Viewer / Copilot / Mail+Calendar,
    notification and suggestion toasts, idle services, telemetry and defrag
    scheduled tasks, hibernation, System Restore, and **visual effects**.

    Visual effects are the biggest single win and the least obvious: animations,
    shadows and transparency are pixels that have to cross RDP, so they cost
    latency on every frame rather than GPU the guest hasn't got.

    Kept, deliberately, each pinned by a unit test — **Defender** (`Z:` is the
    user's real `$HOME` mounted in, and the guest runs arbitrary downloaded
    installers, so it is not a sandbox and its AV is not redundant), **Print
    Spooler** (apps enumerate printers at startup and some hang without it;
    "Print to PDF" is useful when the host is Linux), **WebView2/Edge**
    (installers embed it to draw their own UI), **Windows Update**, and the
    **pagefile** (safe to drop only with RAM to spare, and it fails as an app
    dying mid-install with nothing that says why).

    **`manifest windows-vm --debloat` applies it to a guest already installed.**
    Setup-time debloat is a FirstLogonCommand, and §3's rule bites: no re-running
    setup, so a guest built before the list grew keeps the old one forever. This
    is the way out that isn't a 40-minute reinstall. Explicit, not automatic —
    removing app packages takes minutes, and prepending that to someone's app
    launch is worse than asking; `windows-vm-run` prints a one-line hint instead.

    The privilege split is the whole difficulty, and it is why the runtime script
    is not just the setup one re-run:
    - **An RDP logon can get a filtered token.** Nothing in the guest disables
      UAC (checked — WinApps' own `install.bat` self-elevates with `fltmc` +
      `RunAs`, which is the tell). So the machine-scope half — services,
      scheduled tasks, HKLM policy, provisioned packages, hibernation, System
      Restore — may be refused. With `$ErrorActionPreference = 'SilentlyContinue'`
      over the whole script, refused means **silent**. Same class of bug as §5.
    - **It does not self-elevate**, though WinApps does. An elevated process gets
      a different logon session, and **mapped drives are per-session**, so the
      elevated copy would see no `Z:` — it could neither read the script nor
      write its result back. A UAC consent dialog arriving as a RAIL window is
      also the shape that paints blank.
    - **So it reports instead.** `$admin` is checked, not assumed; the
      machine-scope half is *guarded* by it; `$skipped` names what was refused;
      and the result goes back through the share, the direction that works.
      `.debloat-applied` is stamped **only** on a clean run — stamping a partial
      one would hide the single thing the user needs to know and withdraw the
      offer.
    - **The unelevated half is most of what is felt**: visual effects,
      transparency, animations, notification toasts and per-user app removal are
      all user-scope. A partial run is genuinely useful, which is why it happens
      rather than being refused outright.
    - **The guest turned out NOT to be token-filtered.** First real run on the
      KVM box reported `ok` — i.e. `$skipped` was empty, so `$admin` was true and
      the machine-scope half (services, tasks, HKLM policy, provisioned packages,
      hibernation, System Restore) really did apply over RDP. Good news, and it
      answers a question that was guesswork. The guard stays anyway: it costs
      nothing, it depends on how dockur happens to set the account up, and the
      failure it protects against is silent.
    - **CRLF ate the first run's result.** `Set-Content` writes `ok\r\n`, and
      `$(cat …)` strips the trailing newline but **not** the carriage return — so
      the value was `ok\r`, every arm of the `case` missed, and a completely
      successful debloat was reported as an unrecognised result and left
      unstamped. Read it with `tr -d '\r\n'`. This is the CRLF trap from the
      other direction: elsewhere in this tier the danger is *forgetting* CRLF for
      a batch file Windows reads, and here it is forgetting that anything Windows
      *writes* carries it.
    - **It starts the VM first.** The guest is stopped after `idle_minutes`, so
      on any normal day this command finds it down; without a start-and-wait every
      run would fail as *"the debloat did not report back"*, which reads like the
      script is broken. `rdp_ready` (§19) is now shared between `windows-vm-run`
      and this rather than duplicated. It also touches the activity file, or the
      idle watchdog can stop the VM underneath a debloat that takes minutes.
    - **One body, two callers.** `DEBLOAT_BODY` is shared by `debloat_ps1` and
      `debloat_runtime_ps1` so the lists cannot drift; a test asserts both carry
      it, and that the machine-scope calls sit inside an `$admin` guard rather
      than merely after the check.

    Two traps worth naming. The `Get-AppxPackage *x* | Remove-AppxPackage` form
    every debloat gist uses removes a package **for the calling user only** and
    leaves the provisioned copy, so the next profile Windows creates gets all of
    it back — both removals need `-AllUsers`, and the provisioned one is separate.
    And the exclusion *comments* trip any test that greps for a service name, so
    those assertions match the quoted list-entry form instead; the comments are
    the part worth keeping, because without them the next person re-adds them.

    **Not yet verified on real hardware** — see the open-issues list.

Engine gate: strata/Android orchestration is unit + dry-run + (strata) VM-verified;
**Android/Waydroid rendering is real-hardware-only** (VBox GL 2.1 can't run gralloc).

## Install options (TUI + GUI + `provision`)

Blank-disk **erase** or **alongside** (dual-boot, shrinks Windows/Linux);
**LUKS** (full-disk or /home); **LVM**; **RAID1**; **swap** (none/zram/file/
partition); **NVIDIA** proprietary driver; **printing**; **autologin**; **root
password**; **extra users**; **static IP / VLAN / proxy**. `manifest-os provision`
is the unattended CLI form of all of it (what `audit-vms.sh` drives).

## Status — what's built and how it was verified

| Area | State | Verified on |
|---|---|---|
| Manifest schema + all declarative blocks | ✅ | unit/dry-run + Docker + VM |
| repos, source-paru, packages, 25 desktops | ✅ | Docker (real Arch) |
| system / users / files / snippets / theme / keybindings / wallpaper | ✅ | VM |
| dotfiles clone + per-file place (list, subdir/into) | ✅ | Docker + dry-run |
| variables / survey / `when`+conditional / detect facts | ✅ | unit + VM |
| plugins — custom blocks expand into core (inline + bundled) | ✅ | unit + dry-run |
| HiDPI `display.scale` (desktop+cursor+lock) + settings-app panel | ✅ | VM (14" 4K) |
| bootloader: GRUB (BIOS+UEFI) installs **and boots** | ✅ | VM |
| systemd-boot (UEFI) | ✅ | VM (UEFI) |
| guided TUI + **GTK GUI installer** (all screens) | ✅ | VM |
| full install → reboot into installed desktop | ✅ | VM (niri-rice, **hyprland-pro**) |
| **UEFI hands-off reboot** (efibootmgr boot-order) | ✅ | VM (UEFI) |
| dual-boot alongside Windows (shrink + reuse ESP, per-OS bootloader) | ✅ | real HW (4 concurrent installs, stable) |
| LUKS (systemd `sd-encrypt` + BIOS/UEFI) | ✅ | VM |
| System Snapshots app (save/restore/apply/Designer/settings + **strata-aware**) | ✅ | VM (cage software-render) |
| export / diff / sync / reconfigure / history / rollback | ✅ | VM + dry-run |
| **strata**: Debian/Ubuntu/Fedora/Alpine bootstrap + PATH shims + CLI/TUI/GUI | ✅ | real HW + VM |
| strata GUI foreign apps (passwordless launch, .desktop menu, fonts/terminfo) | ✅ | VM (real XWayland via weston + Xvfb-auth) |
| strata command-not-found + `.deb`/`.rpm` open-to-install | ✅ | unit + dry-run |
| `paru` command-not-found (`manifest paru`) | ✅ | unit + dry-run |
| **Android/Waydroid** (`android` block, lazy lifecycle, `android-install`, `.apkm`) | ✅ | **real HW** (install, ARM libndk, launchers, open-to-install) |
| **Windows wine tier** (`windows` block, oracle, per-app prefix, lazy wine) | ✅ | real HW (Notepad++) |
| **Windows VM tier** (dockur + WinApps RemoteApp) | ✅ **single-window launch works** — needs all three of §16 | real HW (KVM): setup → install → borderless RemoteApp window, screenshotted |
| **Windows VM tier — kiosk session** (`/shell:`, §21, now the default) | ⚠️ built + unit-tested, **not yet run on real HW** | unit only — see the open-issues list for what to check |
| `manifest update` (host + AUR + strata + Flatpak + Waydroid) | ✅ | unit + dry-run |
| WiFi list+connect (rfkill-unblock included) | ✅ | real HW (laptop) |
| Install-log to USB on a real-HW failure | ✅ fixed | needs a real failing USB to re-confirm |
| marketplace boot-test **server** (`server.py`) | ⏳ WIP, unverified | see marketplace/SERVER-TODO.md |

## How to build & test

> **Moving development onto a real Arch machine (in progress).** Everything below
> assumes the historical Windows-host + VirtualBox rig. On a native Arch box most
> of that goes away, and one long-standing blocker disappears with it:
>
> - **The ISO builds natively** — `cargo build --release --features gui` then
>   `sudo ./iso/build.sh`. No tarball-into-the-VM dance, no `arch-chroot`, none of
>   the "don't background jobs inside arch-chroot" or dated-filename traps. The
>   packages likewise: `packaging/build-repo.sh` wants `MANIFEST_PKGVER=0.1.0` and
>   a `$WORK` (default `/home/pkgwork`) holding `pkg/` + `keyring/` and a
>   `manifest-os-$PKGVER.tar.gz` **built from `git archive`, never from the
>   working tree** (the tree carries `iso/work/`, which is tens of GB and once
>   filled the build disk).
> - **The GPG signing key stays wherever the maintainer is.** `sign-repo.sh` runs
>   on the machine holding the private key and nowhere else; only signatures ship.
>   Moving machines means moving that key deliberately, not copying the repo.
> - **The big unlock: KVM.** The Windows VM tier could never be exercised here —
>   VirtualBox has no nested KVM, so *every* bug in it surfaced on the user's
>   hardware, five release cycles in a row. A real Arch box with `/dev/kvm` can
>   run `manifest windows-vm` end to end. **Do this before touching that code
>   again**; the remaining unknown (does a guest installed *with* WinApps'
>   `RDPApps.reg` actually paint a borderless window?) is one local run away.
> - Waydroid rendering also needs real hardware/GPU — same reason, now available.

**Engine (Docker, any host):** `docker build -f docker/Dockerfile -t manifest-test .`
then `docker run --rm manifest-test install examples/reference/bootstrap.json [--dry-run]`.

**Audit the examples before an ISO:** `bash scripts/audit-examples.sh` (fast:
URLs live? packages exist? add `-c` to validate compositor configs). Deeper:
`bash scripts/audit-vms.sh` (full VM installs). Run on an Arch box / the
`manifest-build` VM.

**The ISO (needs Arch + root — can't build on Windows — with `archiso` and
`sbsigntools`):**
`cargo build --release --features gui` then `sudo ./iso/build.sh`
→ `iso/out/manifestos-*.iso`. Built in the `manifest-build` VirtualBox VM;
`build.sh` repairs the Windows-checkout hazards (see Gotchas).

**Write to USB:** balenaEtcher or Rufus "DD Image mode" (isohybrid). With Secure
Boot on, the first start asks to approve the ISO's key (see
[Secure Boot](#secure-boot)).

## The VirtualBox test rig (how this is driven from Windows)

`VBoxManage.exe` at `/c/Program Files/Oracle/VirtualBox/`. **`manifest-build`** =
the always-on ISO builder + package cache; ephemeral `review-*`/`audit-*`/
`hyprtest` VMs are throwaway install targets. The live Arch ISO bundles
`virtualbox-guest-utils`, so `guestcontrol --username root --password ""` works.

- In Git Bash prefix with `export MSYS_NO_PATHCONV=1` (or guest paths get
  mangled). Pass Windows source paths to VBoxManage with **forward slashes**
  (`C:/Users/...`) so `$var` expands cleanly; **never** `copyto --recursive`
  onto files — it truncated every example to 0 bytes once.
- The build VM's real Arch is a **chroot at `/mnt`** (archiso live env is
  ephemeral RAM). Long/backgrounded services must be started from the *live env*
  with `setsid … & disown`, not inside `arch-chroot` (its PID namespace is killed
  when the call returns — this bit seatd/cage and pacoloco).
- The **installed** system has no guest additions: drive it with
  `controlvm keyboardputstring/keyboardputscancode 1c 9c` + `screenshotpng`.
  Its **UEFI Boot Manager menu ignores the Enter scancode** — keep a valid GRUB
  nvram entry so it boots straight through (don't rely on the boot menu).

## Gotchas (these cost real time — read before building)

1. **Windows mangles symlinks + CRLF.** A Windows checkout turns airootfs
   `*.wants/*.service` symlinks into text and adds CRLF → pacman-init/vboxservice
   never run, keyring empty, pacstrap fails; `mkarchiso` chokes on `profiledef.sh`.
   `build.sh` re-links + strips CRLF; `.gitattributes` forces LF.
2. **paru-bin is ABI-fragile** — bootstrap *source* `paru`, never `paru-bin`.
3. **Wayland needs a GPU in VBox** — `modifyvm <vm> --accelerate3d on --vram 128`.
4. **Dead URLs / stale desktop config in examples are invisible to `verify`.**
   A 404 wallpaper URL aborted installs; Hyprland 0.55 rejects `windowrule`-float
   / `togglesplit`. `audit-examples.sh` catches both now — run it before shipping.
   The running compositor's error banner is the authoritative config validator.
5. **Don't over-provision test VMs** — 6–8 GB / 4 vCPU. Big installs can OOM the
   ISO's RAM overlay; several concurrent 6 GB VMs overcommit the host.
6. **`git checkout <file>` to undo a one-line experiment reverts the whole
   file** — including everything uncommitted in it. Undo the edit, or commit
   first. This ate a full turn's work once.
7. **Anything written as a real file at setup time is stale forever.** Package
   upgrades regenerate the thin-stub commands (see the pacman hook above) but not
   files like the VM's `compose.yaml`. If a fix changes such a file, it needs a
   migration in the script that reads it — otherwise `pacman -Syu` silently
   leaves users on the broken version.

## Shipping a package update (the loop used for 0.1.0-25 → -59)

1. `cargo build --bin manifest && cargo test --lib && cargo clippy` — and for
   anything generating shell, pipe it through `sh -n`:
   `./target/debug/manifest __script <name> | sh -n`.
2. Bump `pkgrel` in [`packaging/pkg/PKGBUILD`](https://github.com/thanthal1/manifest-os/blob/arch-reference/packaging/pkg/PKGBUILD), commit,
   push (work happens **on `main`**).
3. Build the packages on Arch (natively on the new machine; historically in the
   `manifest-build` VM). Source tarball from `git archive`, **not** the working
   tree. `find pkg -name '*.pkg.tar.zst' -delete` first — old pkgrels accumulate
   and `repo-add` will index 100+ packages that never get uploaded.
4. **Verify the built binary actually contains the change** before publishing:
   `tar -xf <pkg> usr/bin/manifest && strings usr/bin/manifest | grep <new string>`.
   Cheap, and it has caught a stale build more than once.
5. `packaging/sign-repo.sh` (needs the private key — maintainer machine only),
   then `packaging/publish-repo.sh` (gh release, fixed tag `repo`).
6. Delete the superseded pkgrel's assets so the release stays at 16.
7. Prove it from the outside, not from `packaging/out/`: `curl` the package **and**
   its `.sig` from the release URL and `gpg --verify` both, then look inside the
   downloaded package for whatever the release was for. Two minutes, and it is the
   only check that covers the upload itself.

> **VBoxManage `copyfrom` in a bash loop:** write the host destination with
> forward slashes (`C:/…/out/$f`). In a double-quoted string `"…out\\$f"` collapses
> to `out\$f` — an *escaped* dollar — so every file silently lands in one file
> literally named `out$f`, with exit 0 and a 100% progress bar each time.

## Known gaps / next steps

- **Marketplace review pipeline** ([`marketplace/`](https://github.com/thanthal1/manifest-os/tree/arch-reference/marketplace)): scanner +
  web UI + package cache are **done + verified**; the live **`server.py`** (UI →
  boot a VM → test with the cache) is a **WIP draft, unverified** — pick-up list
  in [`marketplace/SERVER-TODO.md`](https://github.com/thanthal1/manifest-os/blob/arch-reference/marketplace/SERVER-TODO.md). Still to build:
  stage-2 behavioural capture (outbound conns / listeners / fs-diff), resource
  pinning + manifest signing at approval.
- ~~**Android/Waydroid**~~ — **done** (0.1.0-40), confirmed on real HW. Image
  pins, `export`/`diff`/Snapshots capture, `.xapk` OBB and `scan_android` in
  `scan.py` are all closed.
- ~~**Command-not-found delivery**~~ — **done** (0.1.0-38/-39). Generated commands
  are thin stubs (`exec sh -c "$(manifest __script <name>)"`) and a pacman
  PostTransaction hook (`96-manifest-integration.hook` → `manifest
  __refresh-integration`) regenerates the CNF handler, file handlers and MIME
  defaults on every upgrade. `pacman -Syu` alone now delivers behaviour changes.
  **This is why generated scripts must stay stubs** — anything written as a real
  file at setup time (e.g. the VM's `compose.yaml`) does *not* get updated by an
  upgrade and needs its own migration path.
- ~~**Opening a `.exe` left a window that never closed**~~ — **fixed** (0.1.0-69),
  reported on niri. Two independent causes, both in `android::gui_install_script`:
  1. the progress dialog was fed by `tool | zenity --progress`, so it lived until
     the **write end of that pipe** closed — which every child the tool leaves
     behind inherits. Wine daemonises `wineserver`, so "Opening x.exe..." stayed
     up after the install finished. Now the tool logs to a file and the dialog is
     driven by a loop watching the tool's **PID**, ending with `echo 100` (under
     `--pulsate`, `--auto-close` has no other way to know it's done).
  2. `windows-install` draws its **own** dialogs and then hands over to the
     program's real installer window — there is no moment a wrapper can call
     "finished". `.exe`/`.msi` now set `MOS_OWN_UI=1` and skip the progress
     dialog entirely.
  Also: the terminal fallback closed only on `press Enter`, even after a
  successful install — it now closes itself on success and waits only on failure.
  **General rule:** never tie a dialog's lifetime to a pipe a tool's children can
  inherit, and never wrap a tool that has its own UI.
- ~~**Every pacman run failed on a fresh install**~~ — **fixed** (0.1.0-69).
  `call to execv failed (No such file or directory)` after
  `Snapshotting package versions (Manifest OS)...`, on a brand-new install.
  The chroot install writes `/etc/pacman.d/hooks/96-manifest-versions.hook` while
  the only `manifest` is `/usr/local/bin/manifest`, so that path gets baked in —
  and `configure_updates` deletes that binary minutes later once the packages
  install. It removed the *export* hook alongside it but not this one.
  (`repair_hook` didn't catch it either: it runs from the package's integration
  hook *during* that same transaction, when the binary is still there.) Now the
  package owns `96-manifest-versions.hook` too (`/usr/share/libalpm/hooks`,
  pointing at `/usr/bin/manifest`), the installer removes the runtime override,
  and `repair_hook` drops any leftover override once the packaged copy exists.
  **Rule this re-teaches:** a hook that has to name an absolute path belongs in
  the *package*, not in something written at setup time.
- ~~**Windows VM tier — does a RemoteApp paint?**~~ — **done.** It needed all
  three of §16 together (registry permission, automatic sign-in off, and the
  `Z:` share tried first), which is why five releases of registry-only work
  showed nothing. Verified end to end on this KVM box and screenshotted.
  Remaining polish, none of it blocking:
  - **The duration heuristic is gone from the default path** — the kiosk session
    (§21) is judged by the guest's own heartbeat file, which is a real signal
    rather than a stopwatch. It still governs the **RemoteApp fallback**, where
    it remains wrong: it reports success for a launch that painted nothing. The
    reliable signal there is the X11 window class — a real RemoteApp is
    `RAIL:<hex>`, a desktop session is `xfreerdp` / `FreeRDP: <host>` — and
    FreeRDP's log cannot tell them apart (`Invalid appWindow` and
    `xf_rail_monitored_desktop` appear identically in both). Costs an
    `xdotool`-class dependency, hence still deferred.
  - ~~**RemoteApp windows land tiled.**~~ — addressed by §21 rather than fixed:
    the kiosk session presents one client, so there is nothing per-window for a
    compositor to tile. `float_windows` stays for the RemoteApp fallback, where
    the underlying problem is unchanged.
  - `--link` app detection is untested since the cert-pin fix.
- **The kiosk session (§21) has not run on real hardware.** Unit tests cover the
  ordering, the proof-before-success rule, the stamping guard and that both
  paths block; none of that can tell you whether Windows honours `/shell:` on
  *this* guest. What to check on the KVM box, in order: a launch produces one
  window with **no taskbar**; `Z:\.manifest-shell-alive` appears within ~45 s
  (if it never does, `.kiosk-unsupported` gets stamped and you silently fall
  back to RemoteApp — check for that file before concluding anything); a file
  dialog opens *inside* the window rather than as a second client; a second app
  launched while the first is open lands in the same window; and closing the
  window ends the session rather than leaving one to time out 30 s later.
  Compare against `MANIFEST_WINVM_MODE=remoteapp`.
- **Phase 6c — GPU passthrough (`vm-vfio`, §14.3):** not started. The CAD /
  SolidWorks path.
- **Real hardware:** WiFi connect, dual-boot alongside Windows, strata GUI and
  Android are all confirmed. Still to re-confirm the install-log-to-USB fix on a
  real failing USB (not testable in VBox).
- **Catalog/site + a real `manifest-os-release` package + signing key** instead
  of the executor writing branding inline.
- **Move dev to real Arch** — *in progress*; see the note at the top of "How to
  build & test" for what changes and what it unblocks.
- **ISO is behind the package.** Latest ISO is `2026.07.26` (0.1.0-40); the
  package is at **0.1.0-59** (all the Windows work). A consolidated ISO wants
  rebuilding — natively, on the new machine.

## One-line mental model

`manifest.json` is the source of truth. The engine is a thin orchestrator of
standard Arch tools (pacman, paru, systemctl, sed, bootctl…) — no bespoke magic.
The TUI/GUI + archiso turn that engine into a bootable OS; System Snapshots turns
it into a friendly lifecycle app; `marketplace/` gates sharing.
