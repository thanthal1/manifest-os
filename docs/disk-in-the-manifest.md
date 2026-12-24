# Draft: how a manifest could control the disk

**Status: a draft to choose from. Nothing here is built.** Written 2026-12-24,
when btrfs became the installer's default.

## What's odd today

Whether a system has restore points in its boot menu is a line in its manifest
(`system.restore_points`). Whether it *can* have them is decided by the
filesystem, which no manifest can mention. So the installer picks btrfs with a
rule in its own code (`Storage::suggested_filesystem`), then writes
`restore_points: 5` into the manifest to match. The decision is made in the wrong
place, and a setup's author has no say in it.

## What makes the disk different

Everything else in a manifest can be applied again to a running system. This
can't:

1. **Making a filesystem erases it.** `manifest sync` must never do that, however
   the manifest was edited.
2. **Manifests are shared.** One that says `/dev/nvme0n1` is wrong on the next
   computer, and dangerous if it's right.
3. **The computer has a say.** btrfs needs UEFI, and can't list a Windows beside
   it in the boot menu.
4. **A passphrase can't be in there.**

So a manifest can say what kind of disk it wants, and never which disk or what
happens to what's on it. The installer stays the only thing that touches one.

## Way 1: it follows from what the setup wants

No new field. A manifest that asks for restore points needs btrfs, so the
installer suggests btrfs.

```json
"system": { "restore_points": 5 }
```

- That line moves from the installer's code to Manifest OS's base manifest
  (`assets/base.json`). btrfs is then the default *because a manifest says so*.
- A setup with `"restore_points": 0` gets ext4.
- The engine answers "what does this manifest need of a disk?" in one function,
  and the installer asks it.

**For:** small, and nothing to learn: people ask for the feature, not the
filesystem. **Against:** it only covers what follows from a feature. Nobody can
ask for XFS, a separate `/home` or encryption.

To sort out: on ext4 the engine would say at every sync that it can't make
restore points, and install `btrfs-progs` for nothing. It should do neither.

## Way 2: a `disk` block of wishes

```json
"disk": {
  "filesystem": "btrfs",
  "encrypt": true,
  "separate_home": false,
  "swap_gb": 8
}
```

- **Installing:** they're what the disk page starts with. The person can change
  each one, and `encrypt` only means the passphrase is asked for.
- **On a running system:** compared, never applied. `manifest diff` says "Disk:
  ext4, the manifest wants btrfs. This takes a new install", and `sync` carries
  on.
- **`manifest export` and `snapshot`** write down what the disk is, so a
  reinstall from a system's own manifest comes out the same. Today that's lost.
- **No device names, partitions or sizes of `/`.** An unknown key in this block is
  an error, so that nobody thinks it did something.

Who wins, from the top:

1. what the computer can't do (BIOS, a system that stays)
2. the person, on the disk page or in the plan's `storage`
3. the setup
4. Manifest OS's base manifest

A wish that loses is said on the review page, with the reason.

**For:** covers what people choose on the disk page, and gives the same system
again. bootc does this: an image names its default root filesystem, and whoever
installs it can choose another. **Against:** the first block that `sync` can't
carry out, so the engine needs a new kind of difference, "only a new install
changes this". Older engines ignore the block without a word.

## Way 3: the setup asks

The survey already asks every person for a time zone and a keyboard. It could
have questions of its own for the disk, which a setup turns on or words itself:

```json
"survey": [
  { "id": "disk.encrypt", "type": "boolean", "default": true,
    "question": "This is a work laptop. Encrypt it?" }
]
```

The answer lands in Way 2's block. **For:** an author can explain *why*.
**Against:** needs Way 2 first, and puts disk questions in two places.

## Way 4: the whole layout

Disks, partitions, volumes and mount points, as NixOS's disko does.

```json
"disk": { "device": "/dev/nvme0n1", "partitions": [ … ] }
```

**For:** RAID and servers, with nobody at the keyboard. **Against:** breaks points
1 and 2 above. disko erases the disks its configuration names, which is right for
a file about one machine and wrong for one you got from someone else.

This exists already, in the right place: the plan `provision --plan` reads. If it
has to be richer, the plan should grow, not the manifest.

## Separately: what *can* change on a running system

Some things about a disk don't erase anything, so they can be ordinary fields that
`sync` applies: mounting a second drive, a network folder, a swap file, btrfs
compression.

```json
"mounts": [
  { "label": "Games", "at": "/games", "optional": true }
]
```

By label, so it means the same on another computer, and `optional` so that it
starts without the drive. The engine has nothing for this now: `/etc/fstab` is
written once by the installer, and a line added by hand is one no manifest knows
about.

## Suggestion

**Way 1 now.** It's a small change and puts the decision where it belongs. **Way 2
next**, starting with `filesystem` and `encrypt`, and with `export` writing them:
that's what makes a reinstall come out the same. `mounts` whenever someone needs
it; it depends on neither. Way 3 can wait until an author asks. Not Way 4.

Still to decide:

- May a setup ask for encryption so firmly that the person can't turn it off? The
  draft says no: it's their computer.
- When a setup says `"loader": "grub"` and no filesystem, does it get ext4?
  Today btrfs wins and the loader changes. Under Way 1 the setup's own words
  should probably win.

## Sources

- bootc: [bootc-install-config](https://containers.github.io/bootc/man-md/bootc-install-config.html),
  [Fedora's page on the root filesystem](https://docs.fedoraproject.org/mr/bootc/default-rootfs-type)
- disko: [NixOS wiki](https://wiki.nixos.org/wiki/Disko),
  [its README](https://cdn.jsdelivr.net/gh/nix-community/disko@master/README.md)
