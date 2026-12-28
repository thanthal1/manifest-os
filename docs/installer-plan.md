# The installer: the plan from here

This is the next stretch of work, written out in
detail. Where the architecture isn't decided yet, the possible directions are
listed with what each one costs. Nothing in those lists is chosen yet.

Three documents sit beside this one:

- [design.md](design.md): how Manifest OS's own screens look (stock
  libadwaita, the `{ }` logo, plain writing).
- [front-ends.md](front-ends.md): the contract every front-end uses. A plan
  goes in, progress events come out, and manifests are shown through the
  engine's `describe` functions.
- [HANDOFF.md](../HANDOFF.md): the engine gaps and the known drift from `arch-reference`.

## Where things stand

| Piece | State |
|---|---|
| `manifest-os provision --plan --events` | Done. It installs from a plan and reports six fixed stages, with steps and timestamps. |
| Engine `describe::summary`, `survey::questions`, `survey::check_answers`, `manifest describe` | Done. |
| `manifest-gui` | Installs, from welcome to done: network, setup, questions, disk (with encryption, swap, a separate `/home` and a filesystem), account, review, progress. It opens on the live ISO's first console in `cage`. `scripts/gui-test.py` tests it (D11). |
| Storage | Done, except RAID1. |
| VM test (`scripts/vm-test.sh`) | Passes on UEFI and BIOS, and for each disk layout. An install takes about 90 seconds. `scripts/desktop-test.py` then tries an installed desktop. |
| VM screenshots (`scripts/vm-screenshot.sh`) | Works. It boots the ISO, presses keys through QEMU's monitor and saves screenshots. |

The rules still hold, and every section below follows from them:

- **The GUI is a front-end only.** It writes a plan and runs `provision`. It
  never reads a manifest or runs an install step itself.
- **The installed system is the manifest's job; the live system is the OS's.**
  Disks, Wi-Fi, mirrors and the clock are the OS's. Users, login, locale and
  packages belong to a manifest. When the installer needs a choice the
  manifest can't express, the engine gets the field first.
- **Manifest OS's screens stay plain.** Every setup has its own look, and the
  installer has none of its own.

---

## Part 1: The graphical installer, page by page

The pages, in order:

welcome → network → choose a setup → base → questions → disk → account → review →
installing → done (or failed)

Every page has a Back button except installing and done. Nothing on the disk
changes before the review page's button is pressed.

### 1.1 Network

| | |
|---|---|
| Shows | Whether the machine is online. If it isn't, the Wi-Fi networks in range, each with its signal strength and whether it's secured. If there's no Wi-Fi device, a sentence asking for an Ethernet cable. |
| Skipped when | The machine is already online (wired, or Wi-Fi from the welcome shell). |
| Writes into the plan | Nothing. A Wi-Fi network that's joined goes along to the installed system, unless it's switched off on the review page (`keep_wifi`). Static IP and proxy: see 1.9 and the `network` drift row. |
| Comes from | Live-system code (the OS's job). On `arch-reference` it was `probe.rs`: `is_online`, `wifi_device`, `prepare_wifi` (rfkill, bringing the device up), `scan_wifi`, `connect_wifi`. |
| Done when | It's online, or the person chooses to go on offline. Going on offline only makes sense once installs can run offline (Part 3). |

Why it's needed even with the base system on the ISO: pacstrap still syncs the
package databases, and every setup downloads its own packages.

### 1.2 Choose a setup (exists)

The page lists the bundled manifests as the engine describes them: name,
description, desktop. Still to come:

- **The row's detail.** Opening a row shows the rest of the summary: kernel,
  package count, strata, Android, Windows apps, Flatpak, and the survey's
  length. A short sentence comes from the setup's own description, never from
  installer text.
- **Manifests from GitHub** and other addresses: done. Below the list is a field
  for the address. What's fetched has a page of its own, with who it's by and what
  to do when it changes there (the plan's `follow`).
- **Manifests from a USB stick.** `arch-reference` scanned
  removable media for `*.json` (`scan_removable_manifests`). See decision D5.
- **A setup that can't be installed.** It's shown dimmed with the engine's
  error, as now, never hidden.

### 1.3 Questions (the setup's survey)

| | |
|---|---|
| Shows | Each question from `survey::questions`, as the row [design.md](design.md) maps its type to. The label is the row title; the description is its subtitle. |
| Writes into the plan | `answers`: a JSON object from question id to answer, with types kept (`true`, not `"true"`). |
| Checking | `survey::check_answers` runs before the person can go on. A problem shows under its row, and the page scrolls to the first one. |
| Skipped when | The setup has no survey. |
| Defaults | Each question's `default` is filled in. A required question with no default starts empty. |

Type to row (from design.md): text and path become `AdwEntryRow` (path adds a
file chooser), secret becomes `AdwPasswordEntryRow`, boolean becomes
`AdwSwitchRow`, select becomes `AdwComboRow`, multiselect becomes one
`AdwSwitchRow` per option, number becomes `AdwSpinRow`, and color becomes a
row with a `GtkColorDialogButton`.

Decisions: D3 (how a survey is laid out), D4 (when answers are checked).

### 1.4 Disk

| | |
|---|---|
| Shows | Every disk the system could be installed to, with its model, size and what's on it now: each partition's label and filesystem, and any operating system found ("Windows 11, 120 GB used"). The disk the live system booted from isn't listed. |
| Writes into the plan | `disk`: the device path, for example `/dev/nvme0n1`. `alongside`: where on it, if what's there stays. `storage`: the layout (docs/front-ends.md). |
| Now | Erases the whole disk, or keeps what's on it ("What's on it now", shown when there's a system to keep: nothing is chosen until the person chooses). Under that, "Layout": encryption, a separate `/home`, a swap partition, all off by default, and the filesystem: btrfs, or ext4 on BIOS and when another system stays, until the person picks one. The layouts are described in `src/storage.rs`. Under that, on UEFI, "Work with Secure Boot": fixed on when the computer has it on, off otherwise. |
| Later (needed, step 8 below) | RAID1: a plan field, a page option and a VM test, through Bedrock's conversion too. |
| Comes from | Live-system code. On `arch-reference`: `list_install_disks`, `disk_layout`, `detect_existing_os_on`, `partition_used_bytes`. |

The page says plainly what will be lost: "Everything on Samsung SSD 980 (1 TB)
will be erased, including Windows 11." The disk is only named here; it's
erased after the review page.

Decision: D2 (where live-system code lives).

### 1.5 Account

| | |
|---|---|
| Shows | Full name, username (filled in from the full name, and editable), password with a confirmation, and the computer's name. |
| Writes into the plan | `account.username`, `account.password` and `hostname`. |
| Checking | The username must survive the installer's own clean-up (`sanitize_username`) unchanged, or the page shows what it will become. The two passwords must match, and an empty password isn't allowed. The hostname must be a valid name. |
| Missing today | Autologin (a drift row: it needs a `login` field in the engine). |

This page overlaps the setup's survey: a setup's survey may already ask for a
username. Decision D6 is how the two fit together, and it's tied to the
engine's primary-user gap (Part 2).

### 1.6 Review

| | |
|---|---|
| Shows | The setup by name, the disk that will be erased (with what's on it), the account and the computer's name, and the answers. Also a way to see the manifest itself, the actual JSON that will be installed. |
| The button | "Erase Samsung SSD 980 and install", with `destructive-action` styling. After it there's no Back. |
| Writes | The plan file: `/run/manifest-os/plan.json`, mode 0600 and owned by root. It holds the password, so it's deleted when the install ends. |

Decision D8: which manifest the review shows.

### 1.7 Installing

| | |
|---|---|
| Shows | The six stages as a list, the current one marked, and the current step's title under it. Elapsed time comes from the events' `at`. The log is behind an expander, as plain monospace text. |
| Comes from | Events only, never by parsing the log. Progress is counted in stages, as front-ends.md says. |
| Ends | With the one `finished` or `failed` event. If the process exits without either, that counts as a failure, as front-ends.md says. |

Decisions: D1 (how the GUI runs `provision`), D9 (cancelling).

### 1.8 Done, or failed

- **Done:** one sentence and a Restart button. `provision` runs with
  `--no-reboot`, and the GUI reboots when the button is pressed, so the
  person reads the page first. With Secure Boot support it also shows the code
  for the first start's blue screen (the `secure_boot` event).
- **Failed:** the error from the `failed` event and the end of the log, a
  button to save the log, and a button to go back to the review page and try
  again. The disk may be half-written; the page says so.

Decision D10: where logs are saved.

### 1.9 Settings the installed system needs that no page has yet

Timezone, locale, keyboard layout and the installed system's network
(static IP, proxy) were plan fields on `arch-reference`. They describe the installed
system, so they belong to a manifest. Decision D6 covers how they're asked.

### 1.10 Testing the GUI

- **For each page:** `vm-screenshot.sh` boots the ISO, presses keys and takes
  a screenshot after each step.
- **For the whole path:** a GUI install test clicks through every page in the
  VM, installs, reboots, and runs the same checks as `vm-test.sh`.

Decision D11: how the tests drive the GUI.

---

## Decisions for the graphical installer

### D1. How the GUI runs `provision`

**Decided: option 1, a child process with events on a pipe.** The GUI starts
`provision` with `gio::SubprocessLauncher`, passes the pipe's write end as fd 3
(`take_fd`), and reads both the pipe and stdout asynchronously on the main
loop. It keeps every event and log line it reads, for the failure page and
for saving the log. The process boundary means a crash on one side can't take
the other down: `events::emit` ignores a reader that has gone away, and Rust
ignores SIGPIPE, so an install continues if the GUI dies.

The options were:

1. **A child process with events on a pipe.** The GUI spawns
   `manifest-os provision --plan … --events /dev/fd/3 --no-reboot`, reads the
   pipe on the GTK main loop, and reads stdout and stderr for the log view.
   Nothing is shared but the contract. A crash in the install can't take the
   GUI with it.
2. **A child process with events in a file.** The same, but the events go to
   `/run/manifest-os/events.jsonl` and the GUI polls it. Simpler to debug,
   since the file is still there afterwards. Polling adds a little latency.
3. **In-process.** The GUI links `manifest_os::installer` and runs it on a
   thread, as `arch-reference` did. No process boundary, but a panic or a blocking
   call reaches the UI, and the GUI stops being "just a front-end" that any
   other front-end could replace.

Related: the GUI runs as root on the live ISO. Running it anywhere else (an
installed system adding a disk, say) would need polkit or `pkexec` around
`provision`. That's out of scope for now.

### D2. Where live-system code lives (disks, Wi-Fi, the online check)

**Decided: option 4, a library module and JSON subcommands.** The work lives
in `manifest_os::live`, which the GUI calls directly on a worker thread.
`manifest-os disks --json`, `manifest-os wifi scan --json` and the rest print
what the module returns, for the TUI, scripts, other front-ends and the VM
tests. That's the same shape as the engine's `describe::summary` and
`manifest describe`.

The options were:

1. **In the GUI binary.** Quickest. The TUI would need its own copy.
2. **A `live` module in the `manifest_os` library.** The GUI and the TUI share
   it. Only Rust front-ends can use it.
3. **`manifest-os` subcommands with JSON output**, for example
   `manifest-os disks --json` and `manifest-os wifi scan --json`. Any
   front-end in any language can use them, the same way `provision` and
   `manifest describe` work. Each call is a process, which is fine at these
   rates.
4. **Both 2 and 3.** The module does the work and the subcommands print it.

### D3. How a survey is laid out

1. **A flat list, in the manifest's order.** That's what the engine has
   today. Fine for short surveys; long ones become one long page.
2. **Sections from the engine.** A new optional question field (`section`, or
   a `survey` made of groups) puts questions under headings. This is an engine
   change, and the TUI and `manifest install`'s prompts use it too.
3. **Questions that depend on others.** A question shown only when another
   answer matches (`"when": {"install_gaming": true}`), the way `conditions`
   work for packages. This is an engine change, and `check_answers` must skip
   a hidden question.
4. **One page per question, or a few per page**, chosen by the front-end. No
   engine change, but long surveys get slow to click through.

**Decided: options 2 and 3, sections and questions that depend on others,**
both in the engine (`manifest` 30d385b). A question's `section` is its
heading, and a section's questions are kept together. Its `when` asks it only
when earlier answers match, written like every other `when`; for a
multiselect, a value matches when it's picked. A question that isn't asked
takes its default, is never required, and its answer is ignored, both when
installing and in `check_answers`. `survey::check_survey` rejects a `when`
that names a later question or a value the question can't take. Front-ends
get `survey::sections` and `survey::asked` (which questions are asked, given
the answers so far). The questions page draws a group per section and
recomputes what's asked on every change.

### D4. When answers are checked

1. **When the person presses Next.** One `check_answers` call. Problems show
   all at once.
2. **As each row changes.** Problems show while typing. It means checking one
   answer at a time: the engine has that check (`survey::validate`), but it's
   private, so it would need to become public.
3. **Both:** each row as it changes, then the whole survey (required
   questions, unknown ids) on Next.

**Decided: option 3, both.** `survey::check_answer` (public now) checks one
answer. An entry is checked when the person leaves it, and rechecked as they
type once it shows a problem, so a fix clears it at once; switches, lists,
numbers and colours are checked as they change. An empty answer isn't
checked per row. Continue runs `check_answers` for the rest (required
questions), shows each problem under its row, and focuses the first.

### D5. Manifests from outside the ISO

1. **Bundled only.** Simplest, and the only thing a first version needs.
2. **Removable media.** Any `*.json` on a USB stick shows up in the list,
   marked as coming from it. `arch-reference` did this.
3. **A URL or a file chooser.** Typed in, or picked. A URL needs the network
   and an answer to "do you trust this?", since a manifest runs hooks as root.
4. **The marketplace.** Browse published setups. That needs signing and a
   catalogue (Part 4).

### D6. Questions every install asks: account, timezone, locale, keyboard

Today the account and hostname are plan fields that the installer writes into
the manifest. Timezone, locale and keyboard have no home yet.

1. **Plan fields, written into the manifest by the installer.** That's how
   `hostname` and `account` work now: `write_choices` writes them into the
   staged manifest's `users` and `system`. Each new one needs the engine
   field first, then a plan field, then a GUI row. The installer keeps a list
   of fixed questions.
2. **Survey questions in a Manifest OS base manifest.** The base manifest
   (Part 4) asks for timezone, locale and keyboard as ordinary survey
   questions, layered under every setup. The questions page shows them with
   the setup's own. The installer has no fixed questions apart from the disk.
   The account still needs the primary-user gap fixed.
3. **Questions every manifest has, from the engine.** The engine defines
   standard questions (`system.timezone`, `primary user`) that every survey
   implicitly includes unless the manifest sets the value itself. Front-ends
   render them like any other question. This is the largest engine change,
   and the most uniform result: the TUI and `manifest install` ask them too.
4. **A mix.** The account stays a page (1.5) because it's special, with a
   confirmed password and a derived username. Everything else becomes survey
   questions (2 or 3).

**Decided: option 4, the account as its own page, with the rest as
questions every install asks from the engine (option 3).** The engine
(`manifest` 5a2308c) adds `system.timezone`, `system.locale` and
`system.keyboard` to every survey unless the manifest sets them, as
searchable lists read from the live system, under "Language and region".
An answer is written into `system`; with none, nothing is. `system.keyboard`
is new: the XKB layout for desktops, which also picks the console keymap.
The bundled setups stopped hardcoding UTC and `en_US.UTF-8` so they're
asked. The account page asks the full name (a new `full_name` on `users`),
username, password and the computer's name, checked by `manifest_os::plan`
(`username_problem`, `hostname_problem`), the same checks `provision` uses.

### D7. The root account

1. **Locked.** No root password, and the primary user has sudo. Most desktop
   installers do this.
2. **The same password as the primary user.**
3. **Its own password**, asked on the account page. `arch-reference` asked for one.

Whichever it is, it's a `users` entry in the manifest, not a command the
installer runs (`configure_root_password` is a drift row).

**Decided: option 1, locked.** The installer adds `{ "name": "root",
"locked": true }` to the staged manifest unless the manifest says what root
is. The engine (`manifest` 52addd4) locks it only beside a `sudo` user, and
lets rescue and emergency mode open a root shell without a password
(`SYSTEMD_SULOGIN_FORCE`), which `arch-reference` did with `enable_emergency_recovery`.

### D8. Which manifest the review page shows

1. **The file as bundled.** Easy, but it isn't what gets installed: answers,
   the account and the hostname are applied to it afterwards.
2. **The manifest as it will be installed**, with answers, the account and
   the hostname already applied. That's what single-source-of-truth asks for,
   since this is the manifest the system will keep. It needs the result from the engine: a
   function or a `manifest render FILE --answers …` that returns the
   resolved manifest. It also needs the installer's personalization to move
   into the engine (the primary-user gap) or to be callable without
   installing.
3. **The summary, with the JSON behind an expander.** Either 1 or 2 underneath.

**Decided: option 3 over option 2.** The review page lists the choices and
answers, with the manifest as it will be installed behind an expander:
`InstallPlan::installed_manifest` writes the choices in (the same
`write_into` `provision` uses on the staged manifest) and the engine's
`survey::render` (`manifest` d59cfd7) fills in the answers. The password
and `secret` answers are hidden. Hardware conditions are settled on the
machine, so they still show as conditions.

### D9. Cancelling an install

1. **No cancel once it starts.** The page says so before the button is
   pressed.
2. **Cancel until the disk is touched.** Possible during stage 1 (about 45
   seconds). After that, no cancel.
3. **Cancel any time.** `provision` handles SIGTERM by setting the engine's
   cancel flag (`Ctx::with_cancel_flag` exists), stops at the next step and
   sends `failed`. The disk is left half-written, and the done page says so.

**Decided, for now: option 1.** The review page says the install can't be
stopped once it starts, and the installing page has no cancel. Option 3 can
come later, since `Ctx::with_cancel_flag` exists.

### D10. Where the log goes

1. **Kept on the target** (`/var/log/manifest-os/install.log`) on success.
   On failure, saved wherever the person picks.
2. **Also copied to a writable USB stick** on failure, automatically. `arch-reference`
   did this (`writable_removable_mounts`).
3. **Shown, with a copy button.** Nothing is written anywhere.

**Decided: options 1 and 2.** `provision` keeps its own log
(`manifest_os::log`: its stdout and stderr, and so the output of every
command it runs, go through a pipe to the screen and to
`/run/manifest-os/install.log`). When the install ends, either way, the log
goes to `/var/log/manifest-install.log` on the target if it got that far,
and into `logs/` on every writable USB stick, the boot stick included when
it's FAT. Each copy is a `log_saved` event. The failed page says where the
log went and has a button to save it to a stick plugged in afterwards.

### D11. How tests drive the GUI

Now: options 2 and 3 together. `scripts/gui-test.py` runs the installer in a
sandbox on this machine, in `cage` without a screen, finds controls over AT-SPI
and uses them with a virtual mouse and keyboard. A stand-in for `manifest-os`
keeps the plan, which the real one must accept in a dry run. An install from the
live ISO's own installer, in a VM, isn't automated yet.

1. **Keys through QEMU's monitor.** That's what `vm-screenshot.sh` does now.
   Simple, but a change in the page layout breaks the key sequence.
2. **The accessibility tree.** A test inside the VM finds widgets by role and
   name over AT-SPI and clicks them. Robust to layout changes. It needs an
   AT-SPI client on the ISO, or one carried in for tests.
3. **A plan-only mode.** `manifest-gui --write-plan PATH` walks the pages and
   writes the plan instead of installing. A test on this machine compares the
   plan, with no VM needed, and `vm-test.sh` installs from it.
4. **Screenshots compared with reference images.** This catches visual
   regressions, but every libadwaita update changes pixels.

### D12. Translations

1. **None for now.** English only, and every string is written so it can be
   translated later.
2. **gettext.** GTK's own system, which translators know.
3. **Fluent.** Handles plurals and grammar better, but GTK and the desktop
   don't use it.

`arch-reference` had its own table (`i18n.rs`).

---

## Part 2: Engine gaps the rewrite found

Each of these is fixed in `manifest` first, then used here. More detail is in
[HANDOFF.md](../HANDOFF.md#engine-gaps-found-by-the-rewrite).

### 2.1 Bedrock's own settings (the first boot waits on Bedrock's init menu)

Done. `/bedrock/etc/bedrock.conf` holds Bedrock's settings, including the init
menu, its timeout and the default init. Nothing wrote it, so every installed
system showed the menu and waited 30 seconds on each boot.

The engine has a `bedrock` block, with the same sections and keys as that file.
The file only exists after the hijack, and the engine runs before it, so the
installer runs `manifest bedrock` right after converting: it applies the
waiting parts of the recorded manifest. That covers the first boot, which a
first-boot unit would miss, and needs no change to Bedrock.

The base manifest (`assets/base.json`) sets `init.timeout` to 0: Bedrock starts
the default init at once, and still asks if it can't. A setup that wants the
menu sets its own timeout. For one boot, `bedrock_init=<stratum>:<path>` on the
kernel command line picks another init.

### 2.2 The primary user

Done, as `~` and `{{user}}`. The first entry in `users` is the main user:
`~/…` in `files` and `snippets` is their home, and `{{user}}` is their name
anywhere, hooks included. The installer renames that user with the engine's
`users::rename_main_user`, which also covers manifests that still spell the
name out in paths and owners. It can't fix a name spelled out in a hook.

### 2.3 Secrets in the manifest

Done. The manifest with the account's password in it, and the survey's
answers, wait for the engine in `/run/manifest-os-stage`: the live system's
memory, which `arch-chroot` shows the new root. They're never written to the
new disk, so a failed install can't leave them there, and they're deleted
whether it worked or not. The engine sets the password over `chpasswd`'s stdin
and blanks it in what it records. The VM test searches the new disk for it.

A password as a survey `secret` or a hash wasn't needed for this: the first
would only have moved it to the answers file. A `secret` answer used somewhere
else in a manifest, in a `files` entry say, is still recorded in the history
with it, which only root can read.

### 2.4 Strata on Bedrock

Done, in the engine (`src/brl.rs` there): on Bedrock Linux the `strata` block
makes Bedrock's own strata, equal to the `arch` one.

1. While the manifest is applied, the engine builds each distro with that
   distro's own tool, signatures checked, in `/var/lib/manifest-os/strata`. The
   installer says a conversion is coming with `--before-bedrock`.
2. On the first boot `manifest-strata.service` hands them to `brl import`, which
   takes about 10 seconds for Debian and needs no network, and removes itself.
3. On a running system both happen at once: `manifest strata add debian`.

`brl fetch` was the plan. It believes any package the mirror sends (Debian's
comes over plain HTTP), so it's only used, with a warning, for distros the engine
can't build: Arch, CentOS, Devuan, Gentoo, openSUSE and Void. Those need the
network on the first boot, and are tried again on the next one if it fails.

**A package can name its distro** (`src/placement.rs` there): `"debian:cowsay"`
in any package list comes from the stratum of that name, or else the first one
of that distro, or else one the engine makes with defaults. Without a prefix, or
with `arch:`, it's the host's. The lookup before the disk is erased covers
Debian, Ubuntu, Fedora and Alpine too, in their own package lists.

**Still leaning on Arch:** a name without a prefix is Arch's, the first stratum
is always Arch, and it provides the kernel, init and desktop. Next would be
choosing the first distro.

---

## Part 3: Speed, and installing offline

An install now takes about 90 seconds in the VM. What's left, by stage:

| Stage | Time | Where it goes |
|---|---|---|
| Checking this computer | 46 s | Was mostly mirror ranking (`reflector`, up to 45 s); see D13. |
| Installing the base system | 29 s | Installing 156 packages from the ISO. |
| Applying your setup | 12 s | For the test manifest: `htop` and the bootloader. |

### D13. Ranking mirrors

Now: Arch's two own mirrors (geo and Fastly), then the eight that Arch's mirror
status scores best, with no speed test. Speed-testing never finished within its
45 seconds, so it left a single mirror and no backups, and one 404 ended an
install. The options below are for making large downloads faster.

1. **Skip it when the base system comes from the ISO.** Use the geo mirror
   plus Arch's mirror-status list, unranked. Saves about 45 seconds. Large
   setups then depend on whichever mirror the geo service picks.
2. **Rank in the background.** Start `reflector` when the live system boots,
   so it's done before the person reaches the review page.
3. **Rank once, when the ISO is built.** Fast, but the ranking is from the
   builder's location, not the user's, and it goes stale.
4. **Keep it as it is.**

### D14. How much the ISO carries

1. **The base system only** (now). The ISO is 2.6 GB.
2. **Also the packages of every bundled setup.** Installs of bundled setups
   would download almost nothing, but desktops are large: the ISO could pass
   8 GB.
3. **Two ISOs:** a small network one, and a large one carrying everything.
4. **A package cache on a second partition of the USB stick**, filled the
   first time a setup is installed and reused on the next machine.

### D15. Installing with no network at all

1. **Never.** The package databases always sync, so the network is required
   (now).
2. **The base system offline.** The ISO carries a local repository (`repo-add`
   database plus the files), and pacstrap uses it when offline. Setups that
   need more packages still need the network, and the installed system's
   packages are as old as the ISO until its first update.
3. **Fully offline for bundled setups**, together with D14 option 2 or 3.

### D16. A package cache for the VM tests

Not needed while the test manifest is small. When the GUI tests install real
desktops, each run downloads them again.

1. **A caching proxy on this machine**, which the test VM's mirrorlist points
   at. Every package is downloaded once. It needs a way to give the installer
   a mirror (a plan field, or a kernel parameter the live system reads).
2. **This machine's own pacman cache, shared into the VM** (virtiofs), and
   added as a CacheDir. Only pacstrap sees it, unless the engine's chroot
   gets it too.

---

## Part 4: After the graphical installer

Each of these gets its own section in this document when work on it starts.

1. **The Manifest OS base manifest**, layered under every setup. Started:
   `assets/base.json` has the branding (os-release, the logo). The engine
   updates from its own repository (HANDOFF.md, "Updates"), and
   System Snapshots is in every setup with a desktop. If D6 picks option 2, timezone, locale and keyboard live
   here.
2. **The rest of `arch-reference`'s drift, one row at a time:** autologin
   and network. Each becomes an engine feature, then a field
   the installer writes. The list is in HANDOFF.md under "Known drift".
3. **The remaining disk feature:** RAID1. It's the OS's job, and adds a plan
   field and an option on the disk page. `arch-reference` has working code for it.
4. **The TUI**, on the same contract: plan in, events out, describe for
   manifests. If D2 picks option 2 or 4, it shares the live-system code.
5. **The rest of System Snapshots** (HANDOFF.md says what it lacks), **packaging,
   the marketplace.**

---

## Part 5: Housekeeping

- **`/usr/bin/manifest` on the development machine is an old engine.** It
  ignores `login.greeter_command`, so syncing with it would replace that
  machine's greeter. Use a freshly built engine until the package is updated.
- **The Windows apps VM on the development machine isn't declared in any
  manifest.** That's drift: either capture it as a `windows` block or remove
  it.
- **`iso/build.sh` bundles every example in the engine checkout**, uncommitted
  ones included. Building from a clean checkout (or a list of examples) would
  keep work in progress off the ISO.

---

## Order of work

Each step ends with the VM test passing and a commit.

1. **Decide D1 and D2.** Done: a child process with events on a pipe, and a
   `live` module with JSON subcommands.
2. **The network page** (1.1). Done: `manifest_os::live` checks the
   connection and drives iwd over D-Bus, `manifest-os network` and
   `manifest-os wifi` print it as JSON, and the page joins secured networks.
   Tested in the VM with simulated radios (`mac80211_hwsim`), one running an
   access point.
3. **The questions page** (1.3). Done, with D3 and D4 decided. Tested in the
   VM with `scripts/vm-test/all-question-types.json`, which has a question
   of every type, in sections, two asked only when others match. Until the
   disk page exists, Continue shows the plan so far.
4. **The disk page** (1.4), erasing only. Done: `live::disks` lists the
   disks with their partitions and the systems on them (mounted read-only
   to look), leaves out the live medium, and says why a disk can't be used
   (too small, read-only, in use). `manifest-os disks --json` prints it, and
   `provision` refuses a disk that fails the same check. Tested in the VM
   with NVMe, USB and virtio disks, one holding Windows and Ubuntu. Until the
   account page exists, Continue shows the plan so far.
5. **The account page** (1.5). Done, with D6 and D7 decided. The install
   test checks the full name, the locked root, the time zone and the
   keyboard layout on the installed system.
6. **Review, installing and done** (1.6 to 1.8). Done, with D8, D9 and D10
   decided. The ISO installs from the GUI: `provision` runs as a child
   process with its events on fd 3 (D1).
7. **The GUI install test** (1.10). Decide D11 first.
8. **Storage options** (1.4). Done: the filesystem (ext4, btrfs, XFS), a swap
   partition, a separate `/home`, and encryption, which puts LVM inside LUKS.
   btrfs is the default where it can be. It uses systemd-boot and needs UEFI, because Bedrock and GRUB don't
   work together on it. `scripts/vm-test.sh --storage` tests a layout. Still
   to do before a release: RAID1. Installing beside another system is done
   (HANDOFF.md, "Beside another system"). Port RAID1 from `arch-reference`'s
   `installer.rs` (`setup_raid1`), not its manifest work (`install_nvidia_driver`,
   `install_printing`, `configure_autologin`).
9. **Bedrock's settings** (2.1). Done: the `bedrock` block.
10. Part 4, in its order.
