#!/usr/bin/env bash
# Build System Snapshots' pacman package, of the commit that's checked out:
#
#   packaging/build-snapshots.sh OUTDIR
#   packaging/build-snapshots.sh --binary FILE OUTDIR     a program that's built already
#
# It goes in the engine's signed repository, which installed systems update
# from already: put both packages in one folder, and run repo.sh and publish.sh
# from manifest/packaging on that.
set -euo pipefail
src="$(cd "$(dirname "$0")/.." && pwd)"
bin=
if [[ ${1:-} == --binary ]]; then
    bin="$(realpath "$2")"
    shift 2
fi
[[ $# == 1 ]] || { sed -n '4,5p' "$0" | sed 's/^# *//' >&2; exit 2; }
mkdir -p "$1"
out="$(cd "$1" && pwd)"

if [[ -z $bin ]]; then
    if [[ -n "$(git -C "$src" status --porcelain)" ]]; then
        echo "there are uncommitted changes: a package is always of a commit" >&2
        exit 1
    fi
    (cd "$src" && cargo build --release --locked --features gui --bin manifest-snapshots)
    bin="$src/target/release/manifest-snapshots"
fi
# The crate's version and how many commits led here, so a later one is an update.
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$src/Cargo.toml" | head -n1)"
pkgver="$version.r$(git -C "$src" rev-list --count HEAD).g$(git -C "$src" rev-parse --short=7 HEAD)"

work="$(mktemp -d)"
trap 'rm -rf "${work:?}"' EXIT
cp "$src/packaging/snapshots/PKGBUILD" "$work/"
# PACMAN=true: makepkg asks it what's installed, to list all of this computer's
# packages in the one it makes, which is for anyone to download.
(cd "$work" && PACMAN=true MANIFEST_SRC="$src" MANIFEST_BIN="$bin" MANIFEST_PKGVER="$pkgver" PKGEXT=.pkg.tar.zst \
    PKGDEST="$work" SRCDEST="$work" BUILDDIR="$work" makepkg --nodeps --force) >&2
install -m644 -t "$out" "$work"/*.pkg.tar.zst
echo "$out/manifest-snapshots-$pkgver-1-x86_64.pkg.tar.zst"
