# Manifest OS — the ISO

This is what turns the `manifest` engine into an **operating system**: a bootable
Arch-derived live image that launches into the Manifest OS installer.

It is **not** a fork of Arch — there's no such thing. Like CachyOS or
EndeavourOS, Manifest OS is a *derivative distribution*: an [archiso] profile
(`manifest-os/`, derived from archiso's `releng`) + our tools + (later) our own
package repo.

## What's in the profile

- `manifest-os/profiledef.sh` — ISO identity (rebranded to Manifest OS)
- `manifest-os/packages.x86_64` — packages baked into the live system (Arch's
  releng set + our additions). WiFi is handled by `iwd`, already included.
- `manifest-os/airootfs/` — the live filesystem overlay:
  - `usr/local/bin/manifest`, `manifest-os` and `manifest-gui` — the engine
    CLI, the installer CLI and the graphical installer, **baked in at build
    time** by `build.sh` (not committed). Without `manifest-gui` the ISO still
    works and boots to the welcome shell.
  - `usr/share/manifest-os/bedrock/` — Bedrock Linux's installer script, which
    turns each new install into Bedrock; downloaded at build time
  - `root/.zlogin` — on the first console, starts `manifest-gui` in the `cage`
    kiosk compositor (software-rendered, no GPU needed). When it exits, or with
    `manifest.text` on the kernel command line, it runs `manifest-welcome`,
    which brings the network up and shows the `manifest-os provision` command
  - example manifests staged under `usr/share/manifest-os/examples`

## Building (on an Arch host / the VM, as root)

`build.sh` bundles the engine's example manifests and plugins, so it needs a
checkout of [`manifest`](https://github.com/thanthal1/manifest) — by default a
sibling clone (`../manifest`), or wherever `MANIFEST_SRC` points.

```bash
cargo build --release --features gui -p manifest-os -p manifest   # CLIs + the GTK installer
sudo ./iso/build.sh                                # mkarchiso -> iso/out/manifestos-*.iso
```

`-p manifest` builds the engine's own binary, which the installer copies into
every new system. `mkarchiso` needs Arch + root + the `archiso` package. Build it
in the `manifest-build` VM, then boot the resulting ISO. `build.sh` also repairs
the Windows-checkout hazards (mangled systemd symlinks, CRLF) — see HANDOFF's
Gotchas.

### The Bedrock installer and its checksum

Bedrock's userland is GPL-2.0, so it's never committed here. `build.sh` downloads
the release named by `VERSION` in [`src/bedrock.rs`](../src/bedrock.rs) from
Bedrock's GitHub releases into `iso/cache/`, and checks it against
`iso/bedrock.sha256`. The first build without that file records
the checksum (trust on first use). Review it and commit it.

Fixes that Bedrock hasn't released yet are patches in [`bedrock/`](bedrock), and
each says what it waits for upstream. `bedrock/build.sh` patches the installer's
script, rebuilds the one program they change, `etcfs`, from the commit the
release was made from, and puts it in that installer. Everything else in there stays as Bedrock released it. This needs
`meson` and `ninja`, and takes about a minute the first time. The patches are
GPL-2.0, like Bedrock.

`sudo bedrock/test.sh INSTALLER.sh` checks an installer's `etcfs` in 20 seconds.
To move to a new Bedrock release, bump `VERSION`, delete `bedrock.sha256`, and run
that on the new release. If it passes, delete `etcfs-double-close.patch`.
`shim-is-not-grub.patch` can go when `scripts/vm-test.sh --secure-boot --storage
'{"filesystem":"btrfs"}'` passes without it.
Otherwise update the commit in `bedrock/build.sh`.

## The install flow

`manifest-os provision <manifest> --disk /dev/sdX --user NAME --password PW`:

1. **Live environment** — internet check, clock, mirrors, keyring; the manifest
   and the Bedrock installer are checked before the disk is touched
2. **Disk** — erase it: an ESP plus an ext4 root on UEFI, one ext4 root on BIOS
3. **Base** — `pacstrap` a minimal Arch
4. **Manifest** — the account, hostname and a default GRUB bootloader are
   written into the manifest as fields, then `manifest install` runs inside the
   new root
5. **Bedrock** — the finished root is hijacked into Bedrock Linux (the Arch
   install becomes the `arch` stratum); the first boot completes the conversion
6. **Boot order** — on UEFI, the new system becomes the default boot entry

[archiso]: https://gitlab.archlinux.org/archlinux/archiso
