#!/usr/bin/env bash
# Build the Manifest OS ISO. Must run on an Arch host as root, with the
# `archiso` package installed (provides mkarchiso). Typically run in the VM.
#
#   sudo ./iso/build.sh
#
# Output: ./iso/out/manifestos-*.iso
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/.." && pwd)"
# A checkout of the manifest engine (github.com/thanthal1/manifest): its
# example manifests and plugins get bundled onto the ISO. Defaults to a sibling
# clone next to this repository; set MANIFEST_SRC to use another.
engine="${MANIFEST_SRC:-$repo/../manifest}"
if [[ ! -f $engine/Cargo.toml || ! -d $engine/examples ]]; then
    echo "no manifest engine checkout at $engine — clone it there:" >&2
    echo "    git clone https://github.com/thanthal1/manifest \"$repo/../manifest\"" >&2
    echo "or point MANIFEST_SRC at one." >&2
    exit 1
fi
engine="$(cd "$engine" && pwd)"
target="${CARGO_TARGET_DIR:-$repo/target}"
profile="$here/manifest-os"
work="$here/work"
out="$here/out"

if [[ $EUID -ne 0 ]]; then
    echo "must run as root (mkarchiso needs it): sudo $0" >&2
    exit 1
fi
if ! command -v mkarchiso &>/dev/null; then
    echo "mkarchiso not found — install it: pacman -S archiso" >&2
    exit 1
fi

# A FAT volume label is 11 bytes. Writers that EXTRACT the ISO onto a FAT32
# stick rather than raw-copying it (Rufus "ISO Image mode", UNetbootin, plain
# drag-and-drop) set the stick's label from ours and silently truncate it --
# but the kernel cmdline still searches for the full string, finds no medium,
# and the boot dies. This is invisible when you test by dd/Etcher, which
# preserve the real filesystem, so it only ever bites end users.
# `file_permissions` is an associative array, so it needs declaring before the
# source or bash reads the ["/path"] keys as arithmetic and dies. mkarchiso does
# the same. Without this the label reads back EMPTY and the check below passes
# for the wrong reason -- which is worse than not checking at all.
iso_label="$(declare -A file_permissions; . "$profile/profiledef.sh" >/dev/null 2>&1; printf '%s' "${iso_label:-}")"
if [[ -z $iso_label ]]; then
    echo "could not read iso_label from $profile/profiledef.sh — refusing to" >&2
    echo "build blind, since the FAT32 length check below would be meaningless." >&2
    exit 1
fi
if (( ${#iso_label} > 11 )); then
    echo "iso_label '$iso_label' is ${#iso_label} chars; FAT32 allows 11." >&2
    echo "It would truncate to '${iso_label:0:11}' on an extracted USB and the" >&2
    echo "resulting stick would not boot. Shorten it in $profile/profiledef.sh." >&2
    exit 1
fi
echo "iso_label: $iso_label (${#iso_label}/11 chars — survives a FAT32 extraction)"

# Bake the freshly-built binaries into the live filesystem: the `manifest`
# engine (the installer copies it into every new system and runs it there) and
# `manifest-os`, the installer's own command line (text TUI + headless provision).
for name in manifest manifest-os; do
    bin="$target/release/$name"
    [[ -x "$bin" ]] || bin="$repo/dist/$name"
    if [[ ! -x "$bin" ]]; then
        echo "no $name binary found (build with: cargo build --release --features manifest-os/gui -p manifest-os -p manifest)" >&2
        exit 1
    fi
    install -Dm755 "$bin" "$profile/airootfs/usr/local/bin/$name"
    echo "baked in: $bin"
done

# Bake the graphical installer too (built with --features manifest-os/gui).
# If it's missing, the live session falls back to the text installer.
gui="$target/release/manifest-gui"
[[ -x "$gui" ]] || gui="$repo/dist/manifest-gui"
if [[ -x "$gui" ]]; then
    install -Dm755 "$gui" "$profile/airootfs/usr/local/bin/manifest-gui"
    echo "baked in: $gui"
else
    echo "WARNING: manifest-gui not found — build it with 'cargo build --release --features manifest-os/gui -p manifest-os -p manifest';" >&2
    echo "         the ISO will boot straight to the text installer." >&2
fi

# Bake the System Snapshots app (also --features gui). The installer's
# stage_desktop_app looks for `manifest-center` NEXT TO the running binary on
# the live ISO and silently skips the app when absent — so forgetting this
# means every installed desktop quietly lacks its settings/snapshots GUI.
center="$target/release/manifest-center"
[[ -x "$center" ]] || center="$repo/dist/manifest-center"
if [[ -x "$center" ]]; then
    install -Dm755 "$center" "$profile/airootfs/usr/local/bin/manifest-center"
    echo "baked in: $center"
else
    echo "WARNING: manifest-center not found — installed systems won't get the System Snapshots app." >&2
fi

# Ship the example manifests so the TUI can list and install them by name.
# Clean the bundle dir FIRST: install(1) only ever *adds* files, so without
# this the airootfs accumulates every example ever shipped — stale ones then
# show up in the installer picker even after they're removed from examples/.
rm -rf "$profile/airootfs/usr/share/manifest-os/examples"
# Refuse to bake an empty/invalid example — a 0-byte bundle installs onto a
# wiped disk and only fails deep in the chroot ("reading survey block: EOF").
for m in "$engine"/examples/*.json; do
    if [[ ! -s "$m" ]]; then
        echo "ERROR: example $(basename "$m") is empty — aborting build" >&2; exit 1
    fi
    if command -v python &>/dev/null && ! python -c "import json,sys; json.load(open(sys.argv[1]))" "$m" 2>/dev/null; then
        echo "ERROR: example $(basename "$m") is not valid JSON — aborting build" >&2; exit 1
    fi
    install -Dm644 "$m" "$profile/airootfs/usr/share/manifest-os/examples/$(basename "$m")"
done
echo "bundled $(ls "$engine"/examples/*.json | wc -l) example manifest(s)"

# Reference manifests (feature demos + extra desktop configs) go in a subdir.
# `bundled_manifests()` reads the examples dir non-recursively, so these stay
# OUT of the installer picker — but they're still on the ISO and installable by
# an explicit path (e.g. the audit-vms.sh feature scenarios point at them).
#
# OPT-IN for now: ship ONLY the 4 curated examples by default so the shipped
# image carries just the polished set. Build with MANIFEST_BUNDLE_REFERENCE=1
# to also bake the reference manifests (required for audit-vms.sh, whose
# feature scenarios stage `reference/<name>` from the ISO).
if [[ "${MANIFEST_BUNDLE_REFERENCE:-0}" == 1 ]] && compgen -G "$engine/examples/reference/*.json" >/dev/null; then
    for m in "$engine"/examples/reference/*.json; do
        [[ -s "$m" ]] || { echo "ERROR: reference $(basename "$m") is empty — aborting build" >&2; exit 1; }
        install -Dm644 "$m" "$profile/airootfs/usr/share/manifest-os/examples/reference/$(basename "$m")"
    done
    echo "bundled $(ls "$engine"/examples/reference/*.json | wc -l) reference manifest(s) (not shown in picker)"
else
    echo "reference manifests NOT bundled (set MANIFEST_BUNDLE_REFERENCE=1 to include them)"
fi

# Ship the bundled plugins (docker/tailscale/ollama/steam/k3s) so a manifest can
# use their blocks on a fresh install. Clean first (same accumulation reason as
# examples), then bake each validated *.json into the plugin search path.
rm -rf "$profile/airootfs/usr/share/manifest-os/plugins"
if compgen -G "$engine/plugins/*.json" >/dev/null; then
    for p in "$engine"/plugins/*.json; do
        [[ -s "$p" ]] || { echo "ERROR: plugin $(basename "$p") is empty — aborting build" >&2; exit 1; }
        if command -v python &>/dev/null && ! python -c "import json,sys; json.load(open(sys.argv[1]))" "$p" 2>/dev/null; then
            echo "ERROR: plugin $(basename "$p") is not valid JSON — aborting build" >&2; exit 1
        fi
        install -Dm644 "$p" "$profile/airootfs/usr/share/manifest-os/plugins/$(basename "$p")"
    done
    echo "bundled $(ls "$engine"/plugins/*.json | wc -l) plugin(s)"
fi

# Normalize line endings — a Windows checkout may carry CRLF, which makes
# mkarchiso choke when it sources profiledef.sh ($'\r': command not found).
# grep -I skips binary files (e.g. the baked-in manifest binary).
find "$profile" -type f -exec grep -Ilq . {} \; -exec sed -i 's/\r$//' {} + 2>/dev/null || true

# Repair systemd enablement symlinks. A Windows (no-symlink) git checkout turns
# airootfs/etc/systemd/system/*.wants/*.service symlinks into text files holding
# the target path, so systemd ignores them and pacman-init / vboxservice /
# networkd never get enabled (empty keyring -> pacstrap fails on the live ISO).
# Any single-line, space-free file naming a unit is a mangled link; relink it.
while IFS= read -r -d '' f; do
    c="$(cat "$f")"
    case "$c" in
        *$'\n'* | *" "*) continue ;;                       # multi-line / has spaces = real file
        *.service | *.socket | *.target | *.mount | *.timer | *.automount) ln -sfn "$c" "$f" ;;
    esac
done < <(find "$profile/airootfs/etc/systemd/system" -type f -print0)
echo "repaired systemd enablement symlinks"

# Clean the work dir. CRITICAL: unmount anything mkarchiso left mounted under a
# previous run first — otherwise `rm -rf` silently leaves a stale `airootfs.sfs`
# behind, mkarchiso reuses it, and the ISO ships an OLD binary while everything
# else looks fine (baked binary correct, build "succeeds"). Lazy, deepest-first.
mount | awk -v w="$work" '$3 ~ w {print $3}' | sort -r | xargs -r -n1 umount -l 2>/dev/null || true
rm -rf "$work"
mkarchiso -v -w "$work" -o "$out" "$profile"

# Fail loudly if the ISO's embedded binary isn't the one we just baked — the
# only reliable guard against the stale-squashfs trap above.
iso_file="$out/$(ls -t "$out" | grep -m1 '\.iso$')"
if command -v unsquashfs &>/dev/null && [[ -f "$iso_file" ]]; then
    _m=$(mktemp -d); _x=$(mktemp -d)
    if mount -o loop,ro "$iso_file" "$_m" 2>/dev/null; then
        _sfs=$(find "$_m" -name 'airootfs.sfs' -o -name 'airootfs.erofs' 2>/dev/null | head -1)
        unsquashfs -f -d "$_x" "$_sfs" usr/local/bin/manifest &>/dev/null || true
        if [[ -f "$_x/usr/local/bin/manifest" ]] &&
           ! cmp -s "$_x/usr/local/bin/manifest" "$bin"; then
            echo "ERROR: the ISO's baked-in manifest binary is STALE (mkarchiso reused an old squashfs)." >&2
            echo "       Remove $work (after unmounting) and rebuild." >&2
            umount "$_m" 2>/dev/null; rm -rf "$_m" "$_x"; exit 1
        fi
        umount "$_m" 2>/dev/null
    fi
    rm -rf "$_m" "$_x"
fi
echo "ISO written to: $out"
