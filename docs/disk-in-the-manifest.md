# The disk in the manifest

**Status: built as an experiment on 2026-12-24.** The idea came out of a draft with
four ways to do it, which is at the end.

## How it works

The person is asked what they want, the answer is saved in the manifest, and if
the disk changes later, the manifest follows.

```json
"survey": [
  { "id": "work", "type": "boolean", "label": "Will this computer have work files on it?" }
],
"conditional": [
  { "when": { "work": true }, "disk": { "filesystem": "btrfs", "encrypted": true } }
]
```

1. **Asked.** The questions page comes before the disk page, so an answer can decide
   how the disk page starts out. It says what the setup asks for, and the person
   can change all of it. A setup can also have a plain `disk` block, with no
   question.
2. **Saved.** What the person chose is written into the manifest as `disk`:
   filesystem, encrypted or not, a separate `/home`, a swap partition. Never which
   disk, and never the passphrase.
3. **Kept true.** On a running system the block says what the disk *is*. Encrypt it
   in place or convert it, and `manifest diff` shows that as a change made by hand.
   `manifest snapshot`, or the next apply, writes it into the manifest.

So a reinstall from a system's own manifest gets the same kind of disk again.

## Why the disk goes the other way around

Everything else in a manifest is an order: `sync` makes the system match. For a disk
that would mean erasing it, so here the manifest is made to match the system. A
shared manifest that describes another disk can still be applied. It says so, the
disk stays, and what's recorded is the disk there is.

## Who wins, from the top

1. what the computer can't do (btrfs on BIOS, or beside another system)
2. the person, on the disk page or in the plan's `storage`
3. the setup's `disk`
4. what something else in the setup needs: restore points need btrfs

The base manifest (`assets/base.json`) asks for restore points, so a setup that says
nothing gets btrfs. One with `"restore_points": 0` gets ext4, which starts anywhere.
Where the disk ends up as something else, `restore_points` is taken out of the
installed manifest, since the system has none.

With nobody there to ask, a wish that loses is said in the install's log, and an
install whose setup wants encryption stops if the plan has no passphrase. It would
otherwise leave someone's files readable without a word.

## Who does what

- **Engine** (`src/disk.rs`): the block, what a manifest would like once the answers
  are in (`disk::wanted`), that restore points need btrfs, what the disk is, and noticing that it changed.
- **Manifest OS** (`src/plan.rs`, `src/storage.rs`): settling it with the person's
  choices, and laying the disk out.

## Still open

- **Nothing watches the disk.** A change is noticed the next time the engine looks:
  at a `diff`, a `snapshot` or an apply.
- **Answering again doesn't change a disk.** The system keeps its answers, and
  `manifest answers work=true` changes one, but the disk stays as it is, and so does
  what the manifest says it is. Reinstalling from it gives the same disk again.
- **Mounts.** A second drive, a network folder or a swap file can be changed without
  erasing anything, so `sync` could apply those. The engine has nothing for them,
  and a line added to `/etc/fstab` is one no manifest knows about.

## The four ways that were drafted

1. **It follows from what the setup wants.** A setup with restore points gets btrfs.
   No new field, but nobody could ask for encryption. Built on 2026-12-25, beside `disk`.
2. **A block of wishes.** Built, as `disk`.
3. **The setup asks.** Built, with the survey every setup can have already.
4. **The whole layout**, with devices and partitions, as NixOS's disko has. Not in a
   manifest: disko erases the disks its configuration names, which is right for a
   file about one machine and wrong for one you got from someone else. The plan that
   `provision --plan` reads is the place for it.

bootc is the closest to what was built: an image names its default root filesystem,
and whoever installs it can choose another.

## Sources

- bootc: [bootc-install-config](https://containers.github.io/bootc/man-md/bootc-install-config.html),
  [Fedora's page on the root filesystem](https://docs.fedoraproject.org/mr/bootc/default-rootfs-type)
- disko: [NixOS wiki](https://wiki.nixos.org/wiki/Disko),
  [its README](https://cdn.jsdelivr.net/gh/nix-community/disko@master/README.md)
