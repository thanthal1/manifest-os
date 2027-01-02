#!/usr/bin/env bash
# Build the Manifest OS ISO. Must run on an Arch host as root, with the
# `archiso` package installed (provides mkarchiso). Typically run in the VM.
#
#   sudo ./iso/build.sh        # compiles the programs first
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
for tool in sbsign xorriso mcopy; do # for sign.sh, at the very end
    command -v "$tool" &>/dev/null || { echo "error: $tool is needed to sign the ISO: pacman -S sbsigntools libisoburn mtools" >&2; exit 1; }
done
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

# Compile first, or the ISO gets whatever was compiled last, and nothing shows it.
# As the person who ran sudo, whose files these are. BUILT=1 says it's been done
# (scripts/vm-test.sh, which may use another engine).
if [[ -z ${BUILT:-} ]]; then
    if [[ -n ${SUDO_USER:-} && $SUDO_USER != root ]]; then
        echo "compiling the programs"
        (cd "$repo" && sudo -u "$SUDO_USER" -H env CARGO_TARGET_DIR="$target" \
            cargo build --release --locked --features gui -p manifest-os -p manifest)
    else
        echo "WARNING: not run through sudo, so nothing is compiled: these programs may be old" >&2
    fi
fi

# Bake the freshly-built binaries into the live filesystem: the `manifest`
# engine and
# `manifest-os`, the installer's own command line.
for name in manifest manifest-os; do
    bin="$target/release/$name"
    [[ -x "$bin" ]] || bin="$repo/dist/$name"
    if [[ ! -x "$bin" ]]; then
        echo "no $name binary found (build with: cargo build --release --features gui -p manifest-os -p manifest)" >&2
        exit 1
    fi
    install -Dm755 "$bin" "$profile/airootfs/usr/local/bin/$name"
    echo "baked in: $bin"
done

# The same engine as a package, for the systems this ISO installs: pacman has
# it from the start there, so it's updated like everything else. The version is
# the commit's that the program was built from.
rev="$(sed -n 's|^source = "git+https://github.com/thanthal1/manifest?[^#]*#\(.*\)"|\1|p' "$repo/Cargo.lock" | head -n1)"
rm -rf "$profile/airootfs/usr/share/manifest-os/engine"
MANIFEST_REV="${rev:-HEAD}" "$engine/packaging/build.sh" --binary "$profile/airootfs/usr/local/bin/manifest" \
    "$profile/airootfs/usr/share/manifest-os/engine"
for how in build-deb build-rpm; do
    MANIFEST_REV="${rev:-HEAD}" "$engine/packaging/$how.sh" --binary "$profile/airootfs/usr/local/bin/manifest" \
        "$profile/airootfs/usr/share/manifest-os/engine"
done

# Bake in the graphical installer (built with --features gui). Without it the
# ISO still works: the first console falls back to the welcome shell.
gui="$target/release/manifest-gui"
[[ -x "$gui" ]] || gui="$repo/dist/manifest-gui"
if [[ -x "$gui" ]]; then
    install -Dm755 "$gui" "$profile/airootfs/usr/local/bin/manifest-gui"
    echo "baked in: $gui"
else
    rm -f "$profile/airootfs/usr/local/bin/manifest-gui"
    echo "WARNING: no manifest-gui (build with: cargo build --release --features gui -p manifest-os -p manifest);" >&2
    echo "         the ISO will boot to the welcome shell." >&2
fi

# Bake in Bedrock Linux's installer, which converts each new install into
# Bedrock (src/bedrock.rs). It is GPL-2.0 and never vendored here: the pinned
# release is downloaded at build time and checked against iso/bedrock.sha256.
# The first build with no pin records one (trust on first use) — review and
# commit that file, and bump it together with VERSION in src/bedrock.rs.
bedrock_version="$(sed -n 's/^pub const VERSION: &str = "\(.*\)";/\1/p' "$repo/src/bedrock.rs")"
if [[ -z $bedrock_version ]]; then
    echo "couldn't read the Bedrock VERSION from src/bedrock.rs" >&2
    exit 1
fi
bedrock_cache="$here/cache/bedrock-linux-$bedrock_version-x86_64.sh"
bedrock_pin="$here/bedrock.sha256"
if [[ ! -s $bedrock_cache ]]; then
    mkdir -p "$here/cache"
    curl -fL --retry 3 -o "$bedrock_cache.part" \
        "https://github.com/bedrocklinux/bedrocklinux-userland/releases/download/$bedrock_version/bedrock-linux-$bedrock_version-x86_64.sh"
    mv "$bedrock_cache.part" "$bedrock_cache"
fi
bedrock_sum="$(sha256sum "$bedrock_cache" | cut -d' ' -f1)"
if [[ -s $bedrock_pin ]]; then
    read -r pinned_sum pinned_name < "$bedrock_pin"
    if [[ $pinned_name != "bedrock-linux-$bedrock_version-x86_64.sh" || $pinned_sum != "$bedrock_sum" ]]; then
        echo "Bedrock installer doesn't match iso/bedrock.sha256:" >&2
        echo "  pinned: $pinned_sum $pinned_name" >&2
        echo "  got:    $bedrock_sum bedrock-linux-$bedrock_version-x86_64.sh" >&2
        echo "If you bumped VERSION, delete iso/bedrock.sha256 to record the new one." >&2
        exit 1
    fi
else
    printf '%s bedrock-linux-%s-x86_64.sh\n' "$bedrock_sum" "$bedrock_version" > "$bedrock_pin"
    echo "NOTE: recorded the Bedrock $bedrock_version checksum in iso/bedrock.sha256 — review and commit it." >&2
fi
# Fixes Bedrock hasn't released yet go into that installer (iso/bedrock/build.sh).
# The result is kept until the release, a patch or the script changes.
bedrock_installer="$bedrock_cache"
bedrock_patches=("$here"/bedrock/*.patch)
if [[ -e ${bedrock_patches[0]} ]]; then
    bedrock_key="$(cat "$bedrock_cache" "$here/bedrock/build.sh" "${bedrock_patches[@]}" | sha256sum | cut -c1-12)"
    bedrock_installer="$here/cache/bedrock-linux-$bedrock_version-x86_64-patched-$bedrock_key.sh"
    if [[ ! -s $bedrock_installer ]]; then
        echo "building Bedrock $bedrock_version with ${#bedrock_patches[@]} patch(es) from iso/bedrock (about a minute)"
        "$here/bedrock/build.sh" "$bedrock_cache" "$bedrock_installer"
    fi
fi
install -Dm755 "$bedrock_installer" "$profile/airootfs/usr/share/manifest-os/bedrock/bedrock-linux-x86_64.sh"
echo "baked in: $(basename "$bedrock_installer"), from Bedrock's release ($bedrock_sum)"

# Ship the example manifests so `manifest-os provision` can install them by name.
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

# The same checkout does it to these three. As a text file, resolv.conf leaves
# everything that isn't Arch without DNS: Arch's own programs ask systemd.
for f in etc/localtime etc/resolv.conf etc/systemd/system-generators/systemd-gpt-auto-generator; do
    [[ -L $profile/airootfs/$f ]] || ln -sfn "$(cat "$profile/airootfs/$f")" "$profile/airootfs/$f"
done

# Clean the work dir. CRITICAL: unmount anything mkarchiso left mounted under a
# previous run first — otherwise `rm -rf` silently leaves a stale `airootfs.sfs`
# behind, mkarchiso reuses it, and the ISO ships an OLD binary while everything
# else looks fine (baked binary correct, build "succeeds"). Lazy, deepest-first.
mount | awk -v w="$work" '$3 ~ w {print $3}' | sort -r | xargs -r -n1 umount -l 2>/dev/null || true
rm -rf "$work"
# Build against the ISO's own package cache, never the host's: on a derivative
# host (CachyOS, Endeavour…) the host cache can hold the host distro's build of
# a package under the same file name as Arch's, which then fails Arch's
# signature check (seen with pacman itself on CachyOS).
# Mirrors, too: a host may list a single Arch mirror, and one stalled download
# then fails the whole build. Arch's own two come first, as in the installer:
# pacman takes its list of packages from the first that answers, and one of the
# others can be days behind (2026-12-25: an older kernel than the ISO before).
# Then Arch's ranked list (top 10 by its mirror status) and the host's mirrors.
mkdir -p "$here/cache/pkg"
# What the VM tests have downloaded needn't be fetched again. Those files are
# Arch's own (scripts/cache-packages.py compares checksums), and pacman checks
# each one's signature. The rebuilds for newer CPUs aren't Arch's.
kept="$here/../audit-results/pkg-cache"
if [[ -d $kept ]]; then
    find "$kept" -maxdepth 1 -name '*.pkg.tar.zst*' ! -name '.*' ! -name '*.part' ! -name '*_v[34].pkg*' \
        -exec cp -n --reflink=auto -t "$here/cache/pkg" {} +
fi
mirrorlist="$here/cache/mirrorlist"
{
    printf 'Server = https://%s.mirror.pkgbuild.com/$repo/os/$arch\n' geo fastly
    curl -fsS --retry 3 --max-time 30 \
        'https://archlinux.org/mirrorlist/?country=all&protocol=https&ip_version=4&use_mirror_status=on' |
        sed -n 's/^#Server/Server/p' | head -n 10 || true
    grep '^Server' /etc/pacman.d/mirrorlist 2>/dev/null || true
} | awk '!seen[$0]++' > "$mirrorlist"
echo "mirrors for the build: $(grep -c '^Server' "$mirrorlist")"
sed -e "s|^#\?CacheDir.*|CacheDir    = $here/cache/pkg/|" \
    -e "s|^Include = /etc/pacman.d/mirrorlist|Include = $mirrorlist|" \
    "$profile/pacman.conf" > "$here/cache/pacman.conf"

# Carry the base system's package files on the ISO, so an install's pacstrap
# takes them from here instead of downloading ~700 MiB from a mirror. That's
# faster, works on a slow link, and is kinder to the mirrors. The list comes
# from the installer itself (`manifest-os iso-packages`), so the two can't
# drift. pacman resolves the dependencies against an empty database, as for a
# fresh root; files already in the build's cache aren't downloaded again.
# If the mirrors have moved on by install time, pacstrap simply downloads the
# newer versions: pacman only takes a file that's exactly the version it wants.
carried="$profile/airootfs/usr/share/manifest-os/pkg"
rm -rf "$carried"
mkdir -p "$carried"
mapfile -t base_pkgs < <("$profile/airootfs/usr/local/bin/manifest-os" iso-packages)
basedb="$(mktemp -d)"
pacman -Syw --noconfirm --config "$here/cache/pacman.conf" --dbpath "$basedb" "${base_pkgs[@]}" >/dev/null
# Each package's detached .sig comes along: Arch's databases no longer embed
# signatures, and pacman downloads a cached package again when its .sig is
# missing.
pacman -Sp --config "$here/cache/pacman.conf" --dbpath "$basedb" "${base_pkgs[@]}" |
    sed 's|.*/||' | while read -r f; do
        for g in "$f" "$f.sig"; do
            [[ -f "$here/cache/pkg/$g" ]] || { echo "ERROR: $g isn't in the build's package cache" >&2; exit 1; }
            cp -l "$here/cache/pkg/$g" "$carried/" 2>/dev/null || cp "$here/cache/pkg/$g" "$carried/"
        done
    done
rm -rf "$basedb"
echo "carried: $(ls "$carried" | grep -vc '\.sig$') packages for the base system ($(du -sh "$carried" | cut -f1))"

mkarchiso -v -C "$here/cache/pacman.conf" -w "$work" -o "$out" "$profile"

# So that it starts with Secure Boot on. The key that signs it is the builder's
# own, and stays with them.
owner="$(stat -c %U "$repo")"
keys="${MANIFEST_ISO_KEYS:-$(getent passwd "$owner" | cut -d: -f6)/.local/share/manifest-os/iso-key}"
# Made as them: made by root, the folder around it would be root's too, and Windows
# apps, which are kept in there, couldn't be set up.
sudo -u "$owner" mkdir -p -m 700 "$keys" 2>/dev/null || true
"$profile/airootfs/usr/local/bin/manifest" secure-boot fetch "$here/cache/shim"
"$here/sign.sh" "$out/$(ls -t "$out" | grep -m1 '\.iso$')" "$here/cache/shim" "$keys"
chown -R "$owner:" "$keys"

# Fail loudly if the ISO's embedded binary isn't the one we just baked — the
# only reliable guard against the stale-squashfs trap above.
iso_file="$out/$(ls -t "$out" | grep -m1 '\.iso$')"
if command -v unsquashfs &>/dev/null && [[ -f "$iso_file" ]]; then
    _m=$(mktemp -d); _x=$(mktemp -d)
    if mount -o loop,ro "$iso_file" "$_m" 2>/dev/null; then
        _sfs=$(find "$_m" -name 'airootfs.sfs' -o -name 'airootfs.erofs' 2>/dev/null | head -1)
        unsquashfs -f -d "$_x" "$_sfs" usr/local/bin/manifest &>/dev/null || true
        if [[ -f "$_x/usr/local/bin/manifest" ]] &&
           ! cmp -s "$_x/usr/local/bin/manifest" "$profile/airootfs/usr/local/bin/manifest"; then
            echo "ERROR: the ISO's baked-in manifest binary is STALE (mkarchiso reused an old squashfs)." >&2
            echo "       Remove $work (after unmounting) and rebuild." >&2
            umount "$_m" 2>/dev/null; rm -rf "$_m" "$_x"; exit 1
        fi
        umount "$_m" 2>/dev/null
    fi
    rm -rf "$_m" "$_x"
fi
# iso/sources.py runs as the builder, and writes here.
mkdir -p "$here/cache/sources"
chown "$owner:" "$out" "$here/cache/sources"
echo "ISO written to: $out"
[[ -n ${QUICK_ISO:-} ]] || echo "Before you publish it, collect the source code that has to go with it: iso/sources.py $iso_file"
