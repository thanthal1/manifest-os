# The front-end contract

Every way of installing Manifest OS (the graphical installer, a future TUI, a
script, the VM test) talks to the installer the same way: it writes an **install
plan**, runs **`manifest-os provision`** on it, and reads **progress events**
back. A front-end never runs install steps itself, never reads or edits the
manifest itself, and never needs root for anything but starting `provision`.

```bash
manifest-os provision --plan plan.json --events /dev/fd/3 3>events.pipe
```

Because every front-end runs the same command, the VM test
([`scripts/vm-test.sh`](../scripts/vm-test.sh)) tests the installer's path
for all of them.

## Showing a manifest before installing it

A front-end shows what a manifest builds, asks its survey questions and checks
the answers, all through the engine, never by reading the manifest itself:

| Need | Rust (the `manifest` crate) | Any language |
|---|---|---|
| What it builds: name, description, desktop, kernel, strata, package count, survey, `warnings` to show before installing, and `bases` (below) | `manifest::describe::summary(raw)` | `manifest describe FILE` (JSON on stdout) |
| Just the survey questions | `manifest::survey::questions(raw)` | the `survey` field of `manifest describe` |
| Check answers by the install's own rules | `manifest::survey::check_answers(&questions, &answers)` | `manifest describe FILE --answers a.json`: a `problems` list, and exit code 1 if it isn't empty |
| Check one answer, as a row is filled in | `manifest::survey::check_answer(&question, &answer)` | |
| The questions under their headings | `manifest::survey::sections(&questions)` | each question's `section`; a section's questions are consecutive |
| Which questions are asked, given the answers so far | `manifest::survey::asked(&questions, &answers)` | each question's `when`, which `--answers` applies: a question that isn't asked is never a problem |

`bases` has every distro the system can be built on, for the person to choose from:

```json
{"base": "debian", "name": "Debian 13", "about": "Changes little for years, apart from fixes",
 "problem": null, "changes": ["Debian's own kernel, not `cachy`", "…"]}
```

`problem` says why this setup can't be on that one (show it, dimmed, with the
reason), and `changes` what's different there from the setup as it's written. The one with
neither is what it's written for: start from that. Put another choice in the plan's
`base`.

Each problem names the question's `id` and a `message` a person can read
("`blue` must be one of: dark, light"). Put only the asked questions'
answers in the plan, and recompute what's asked whenever an answer changes. Draw the questions with the widgets in
[design.md](design.md#layout-of-the-installer).

On a system that's running, `manifest answers --json` has the questions with the
answers they got, and `manifest answers --from -` changes some. System Snapshots
does that. `src/form.rs` draws the questions for both apps.

## The live system: the network and the disks

Before an install, a front-end checks that the machine is online and, if it
isn't, offers Wi-Fi; then it lists the disks to install to. This is the live system only: nothing here configures the
installed system, though it gets the Wi-Fi network from here (the plan's `keep_wifi`). Live-system code lives in `manifest_os::live`, and each
function is also a command that prints JSON:

| Need | Rust (`manifest_os::live`) | Any language |
|---|---|---|
| Online, and the Wi-Fi device if any | `network_status()` | `manifest-os network --json` → `{"online":false,"wifi":{"name":"wlan0","hard_blocked":false}}` (`wifi` is `null` without a device) |
| The networks in range, strongest first | `wifi_scan(dev)` | `manifest-os wifi scan --json` → `[{"ssid":"Home","security":"psk","signal_dbm":-48,"bars":4,"connected":false,"known":false}]` |
| The disks to install to, and what's on them | `disks()` | `manifest-os disks --json` → `[{"path":"/dev/nvme0n1","model":"Samsung SSD 980","size_bytes":500107862016,"transport":"nvme","removable":false,"partitions":[{"path":"/dev/nvme0n1p2","size_bytes":400000000000,"fstype":"ntfs","label":"Windows"}],"systems":["Windows"],"problem":null}]` |
| Join a network | `wifi_connect(dev, ssid, passphrase)` → whether it's online after | `printf '%s\n' "$pw" \| manifest-os wifi connect Home --passphrase-stdin --json` → `{"connected":true,"online":true}` |

- `security` is iwd's type: `open`, `psk` (a password), `8021x` (enterprise,
  not joinable from here yet) or `wep` (not supported by iwd).
- `hard_blocked` means the radio is off by a switch or key; ask the person to
  turn it on. Soft blocks are cleared automatically.
- A password is read from standard input, never from an argument, so it
  doesn't show in the process list. iwd keeps it in its own file (mode 0600)
  on the live system. A wrong one isn't kept.
- `joined_wifi()` (Rust only, as root) is the network it's on, as the installed
  system will get it, or why that can't be. It holds the password: don't show it.
- Joined but not online (`"online":false`) is possible: no DHCP yet, or a
  captive portal.
- The disk the live system runs from isn't in `disks`. A disk that can't be
  installed to is, with `problem` saying why in a sentence ("it's too small.
  Manifest OS needs at least 20 GB.", "the running system is on it."): show
  it, dimmed. `systems` names the operating systems found, by mounting
  partitions read-only to look, so it's empty unless run as root.
  `Disk::title()` and `human_size` give the names to show: "Samsung SSD 980
  (500 GB)". `provision` checks the plan's `disk` the same way
  (`check_install_disk`) before touching anything.
- `room` lists where on a disk Manifest OS could go without erasing it (root
  only, like `systems`): `[{"shrink":"/dev/nvme0n1p3","holds":"Windows","most_bytes":185000000000}]`.
  `shrink` is the partition that would get smaller, or `null` for free space.
  If there's nowhere, `no_room` says why in a sentence ("Windows isn't fully
  shut down…"). On a disk with a system that could stay, don't choose between
  keeping and erasing for the person.
- The commands refuse to run where NetworkManager manages Wi-Fi, since iwd and
  NetworkManager would fight over the card. They're for the live ISO.

## The install plan

A JSON object. Only `disk` and `manifest` are required. Unknown fields are an
error, so a typo fails loudly instead of being ignored.

```json
{
  "disk": "/dev/nvme0n1",
  "storage": { "filesystem": "ext4", "passphrase": "…", "root_gb": 80, "swap_gb": 8 },
  "manifest": "sway-pro",
  "account": { "username": "ada", "password": "…", "full_name": "Ada Lovelace" },
  "hostname": "ada-laptop",
  "answers": { "timezone": "Europe/Dublin", "autologin": true, "port": 8080 }
}
```

| Field | Meaning |
|---|---|
| `disk` | The whole disk to install to. It's **erased**, unless `alongside` is there. |
| `mirror` | A package mirror to try before the others, as pacman writes one: `http://mirror.lan/$repo/os/$arch`. |
| `keep_wifi` | `false` keeps the Wi-Fi network this computer is on out of the installed system. Left out, `provision` writes it into the manifest's `network.wifi` with its password, and the installed system joins it by itself. Show that before installing. An enterprise network can't go along; the log says so. |
| `alongside` | Keep what's on the disk. `{"shrink": "/dev/nvme0n1p3", "gb": 80}` makes that partition 80 GB smaller and installs in the room; `{}` installs in the largest free space. Take the choices from the disk's `room`. Not with btrfs. |
| `storage` | How it's laid out. What's left out is as the setup asks for (the manifest's `disk`), or else it's one filesystem filling the disk. See below. |
| `manifest` | A path (anything with a `/` or ending in `.json`), one on GitHub (`github.com/you/setup`, or a link to the file) or at another web address, or the name of a manifest bundled on the ISO (`/usr/share/manifest-os/examples/<name>.json`). `manifest::follow::read` gets one from an address. A front-end that shows it first keeps what it got and gives that file's path, so that what's installed is what was reviewed. |
| `base` | The distro to build the system on, as the manifest's `base` says it: `"debian"`, or `{"distro": "debian", "suite": "sid", "mirror": "…"}`. For a setup that doesn't say one: the engine rewrites it for that base (`manifest::port`), and it's refused for one that's made for another. Left out, it's what the setup says, or Arch. `provision` also looks through that distro's package lists, and takes any package that isn't there from Arch. |
| `follow` | The repository the installed system is to follow, and what to do when it changes there: the manifest's `follow`, `{"source": "https://github.com/you/setup", "updates": "ask"}`. `manifest::follow::Follow::at(address, updates)` makes it from an address, and fails for one that isn't a repository's. Left out, a manifest from an address is installed once and not followed. Say what `auto` means before someone chooses it: whoever can change the repository can then change the computer, as root. |
| `secure_boot` | `true` sets the system up to start with Secure Boot on (the manifest's `boot.secure_boot`). Left out, it's done if Secure Boot is on now (`manifest::secureboot::on()`), and then whatever this says: the computer wouldn't start it otherwise. |
| `account` | The person's account: `username`, `password` and optionally `full_name`. It becomes the manifest's first user, with sudo, and root is locked beside it unless the manifest says what root is. `manifest_os::plan::username_problem` and `hostname_problem` check them as `provision` will. |
| `hostname` | Overrides the manifest's `system.hostname`. |
| `answers` | Answers to the manifest's survey questions, by question id. Values keep their JSON type: `true`, `8080`, `["a", "b"]`. This includes the questions every install asks (`system.timezone`, `system.locale`, `system.keyboard`), which `manifest describe` lists with the rest. |

`storage` has five fields, all optional. Sizes are in GB (powers of 1000):

| Field | Meaning |
|---|---|
| `filesystem` | `btrfs`, `ext4` or `xfs`, for the system and `/home`. Left out, it's what the setup asks for. One that asks for restore points (`system.restore_points`) needs btrfs, and Manifest OS's base manifest does, so that's the usual one. It's ext4 for a setup that turns them off, on BIOS, and on a computer that keeps another system, on any of its disks. btrfs needs UEFI, and starts with systemd-boot whatever the manifest says. That can go back to before an update, and can't list other systems. On another filesystem `system.restore_points` is taken out of the installed manifest. `Storage::fitting_filesystem` says which it would be, for a front-end that shows it. |
| `passphrase` | Encrypt the disk (LUKS2), all but `/boot`. It's typed each time the computer starts. At least 8 characters, and only unaccented ones, since a bare console asks for it. |
| `root_gb` | Give the system this much, and a separate `/home` the rest. |
| `swap_gb` | Add a swap partition of this size, inside the encryption if there is any. Compressed swap in memory isn't a disk choice: Manifest OS's base manifest turns it on (`system.zram`). |
| `settled` | `true` when a person has gone through all of this: what the setup asks for no longer counts. A front-end with a page for the disk starts it from `plan::wanted(raw, answers)` and sets this. Without it, a setup that asks for encryption is refused if there's no `passphrase`. |

An install with `alongside` that fails takes its own partitions away again and
leaves the room it made as free space. So never run the same plan twice: read
the disks again, and choose anew. With the same `shrink`, the other system would
get smaller a second time.

`Storage::problem(disk_bytes, uefi)` says what's wrong with a choice in a
sentence, and `InstallPlan::layout_problem(disk, uefi)` does for `alongside` and
`storage` together, as `provision` will. `Storage::summary()` describes it in a line
for a review page. The passphrase is only ever used to make and open the
container: it's never written to the manifest, the log or the events.

Everything in a plan except `disk`, `alongside` and `mirror` ends up as fields in the
manifest the engine applies. Of `storage`, that's what kind of disk it became, as
the manifest's `disk`: a record, since only an installer lays out a disk
([disk-in-the-manifest.md](disk-in-the-manifest.md)).

The plan holds passwords, so write it somewhere only root and the front-end
can read (mode `0600`), and delete it after the install. `provision` never
echoes it, in the log or in events.

## Running it

| Flag | Meaning |
|---|---|
| `--plan PATH` | The install plan. It can't be combined with a manifest argument, `--disk`, `--user`, `--password`, `--hostname` or `--answers`. |
| `--events PATH` | Write progress events to this file or pipe: a FIFO, or `/dev/fd/N` for a pipe the front-end opened. |
| `--dry-run` | Print every step without touching anything. It still checks the plan and the manifest, so a front-end can dry-run a plan to learn whether it would be accepted. It doesn't look the packages up, which a real install does before it touches the disk. |
| `--no-reboot` | Don't reboot at the end. |

The exit code is 0 on success and 1 on failure. The human-readable log goes to
stdout and stderr, unchanged with or without `--events`. Show it as text; don't
parse it.

## Progress events

One JSON object per line, tagged by `"event"`, flushed as each happens. Every
event ends with `at`: when it happened, in seconds since the Unix epoch (with
milliseconds). Use it for elapsed time; the difference between two `stage`
events is how long a stage took.

```json
{"event":"started","disk":"/dev/vda","manifest":"sway-pro","firmware":"uefi","dry_run":false,"stages":["Checking this computer","Preparing the disk","Installing the base system","Applying your setup","Converting to Bedrock Linux","Finishing"],"at":1766350000.125}
{"event":"stage","index":2,"total":6,"title":"Preparing the disk","at":1766350031.5}
{"event":"step","title":"Partitioning","at":1766350032.07}
{"event":"finished","reboot":true,"at":1766350560.9}
{"event":"failed","message":"No internet connection. Connect to Wi-Fi or plug in an Ethernet cable, then try again: the base system is downloaded during install.","at":1766350004.2}
```

| Event | When | Fields |
|---|---|---|
| `started` | First, once. | `disk`, `manifest`, `firmware` (`uefi` or `bios`), `dry_run`, and `stages`: every stage title, in order. |
| `stage` | A stage begins. | `index` (from 1), `total`, `title`. |
| `step` | A step begins inside the current stage. | `title`: the same text the log shows in brackets. |
| `warning` | Something went wrong that the install carried on without, or the setup leaves something out that a person may expect, like networking. | `message`: what, and what the person can do about it. Show it when the install ends. |
| `secure_boot` | The new system is signed with a key this computer doesn't know yet. Not sent otherwise. | `code`: what the person types at the next start, on a blue screen: “Enroll MOK”, “Continue”, “Yes”, the code, “Reboot”. **Show it when the install ends**, so it can be written down: without it the system doesn't start with Secure Boot on. |
| `log_saved` | Near the end, once per copy of the install log. | `path`, and `place`: `target` (on the installed system, at that path) or `usb` (on a USB stick, at that path from its top). Show where the log went, especially after a failure. |
| `finished` | Last, on success. | `reboot`: whether the machine reboots next. |
| `failed` | Last, on failure. | `message`: the error, as the log shows it. |

**Draw progress from stages, not steps.** The six stages are fixed. The steps
inside them change with the manifest and the machine (a manifest without
a desktop has no login screen step, for example).

A run ends with exactly one `finished` or `failed`. If neither arrives and the
process exits, treat it as a failure and show the log. A failure to parse the
command line happens before events are opened: it exits with code 2 and a
message on stderr.

Events are best-effort: if the front-end stops reading, the install carries
on.

`provision` keeps its own log, everything it and the commands it runs print,
in `/run/manifest-os/install.log` (mode 0600) while it runs. When the install
ends, either way, it copies the log to `/var/log/manifest-install.log` on the
installed system (if it got that far) and into a `logs/` folder on every
writable USB stick, including the one it booted from when that one is FAT.
It never writes to the disk it installs to other than that, and unmounts any
stick it mounted, so the stick can be pulled out.
