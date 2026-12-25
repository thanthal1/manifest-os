#!/usr/bin/env bash
# Bedrock Linux's installer with the patches in this directory.
#
#   iso/bedrock/build.sh OFFICIAL.sh OUTPUT.sh
#
# The patches are fixes that Bedrock doesn't have in a release yet; each says
# what it waits for upstream. They touch the installer's own script or Bedrock's
# other scripts, which are patched as they are, or four programs: etcfs, which
# serves /etc; crossfs, which serves /bedrock/cross; and bouncer and strat, which
# start another distro's programs. So this builds those, from the commit the
# release was made from and with Bedrock's own makefile, and puts them and the
# patched scripts in the official installer. Everything else in there stays what
# Bedrock released. Its signature no longer fits, so it is left out; the hijack
# doesn't look at it.
#
# When a Bedrock release has the fixes: bump VERSION in src/bedrock.rs, and
# delete the patches. With none left, iso/build.sh takes the release as it is.
#
# Needs git, patch, gcc, make, meson, ninja, python and linux-api-headers. Sources are
# kept in iso/cache/bedrock-src.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
official="$(realpath "$1")"
output="$(realpath -m "$2")"
cache="$here/../cache/bedrock-src"

# Bedrock 0.7.31, and the libraries those are linked with. Commits, so git
# itself checks what it downloads. Bedrock's makefile would take the newest.
bedrock_commit=e08b28710a20eb1aa0cab47469f762624d99c459
libfuse_commit=2a6da8cb338b1718e899240d1d43d52e311e504a # 3.18.1
musl_commit=0784374d561435f7c787a555aeab8ede699ed298    # 1.2.5

for tool in git patch gcc make meson ninja python; do
    command -v "$tool" >/dev/null || { echo "building Bedrock's programs needs $tool" >&2; exit 1; }
done

# fetch NAME URL COMMIT: that commit, in the cache.
fetch() {
    local dir="$cache/$1"
    [[ -d $dir/.git ]] || git init -q "$dir"
    git -C "$dir" cat-file -e "$3^{commit}" 2>/dev/null || git -C "$dir" fetch -q --depth=1 "$2" "$3"
}
mkdir -p "$cache"
fetch bedrock https://github.com/bedrocklinux/bedrocklinux-userland.git "$bedrock_commit"
fetch libfuse https://github.com/libfuse/libfuse.git "$libfuse_commit"
fetch musl git://git.musl-libc.org/musl "$musl_commit"

work="$(mktemp -d)"
trap 'rm -rf "${work:?}"' EXIT
export_to() { mkdir -p "$2" && git -C "$cache/$1" archive "$3" | tar -x -C "$2"; }
export_to bedrock "$work/bedrock" "$bedrock_commit"
export_to libfuse "$work/bedrock/vendor/libfuse" "$libfuse_commit"
export_to musl "$work/bedrock/vendor/musl" "$musl_commit"
touch "$work"/bedrock/vendor/{libfuse,musl}/.success_fetching_source

cd "$work/bedrock"
cp -r src/slash-bedrock "$work/released"
cp src/init/init "$work/init"
for patch in "$here"/*.patch; do
    [[ -e $patch ]] || continue
    outside="$(git apply --numstat "$patch" | cut -f3 | grep -Ev '^(Makefile$|src/((etcfs|crossfs|bouncer|strat)/|init/init$|installer/installer\.sh$|slash-bedrock/(libexec|share)/))' || true)"
    if [[ -n $outside ]]; then
        echo "$(basename "$patch") changes $outside, and this only rebuilds etcfs, crossfs, bouncer and strat and patches scripts" >&2
        exit 1
    fi
    git apply "$patch"
    echo "  · Bedrock patch: $(basename "$patch" .patch)"
done

# The makefile takes the kernel's headers from a clone of the whole kernel.
# Those of linux-api-headers are the same thing, already installed.
# Its first line. Not through head, which can close the pipe before it's done
# writing: that ended the build one time in twenty.
arch="$(./detect_arch.sh)"
arch="${arch%%$'\n'*}"
log="$work/build.log"
build() { make "$@" CFLAGS=-O2 >>"$log" 2>&1 || { tail -n 40 "$log" >&2; echo "building Bedrock's programs failed" >&2; exit 1; }; }
build builddir
cp -r /usr/include/{linux,asm,asm-generic} "build/$arch/support/include/"
mkdir -p vendor/linux_headers
touch vendor/linux_headers/.success_fetching_source
touch "build/$arch/completed/linux_headers"
MAKEFLAGS="-j$(nproc)" build etcfs crossfs bouncer strat
strip "build/$arch/bedrock/"{libexec/{etcfs,crossfs,bouncer},bin/strat}

# The release's script has Bedrock's shared functions in front, so the same lines
# are further down in it.
sed '/^-----BEGIN TARBALL-----$/,$d' "$official" >"$work/script.sh"
for patch in "$here"/*.patch; do
    [[ $(git apply --numstat "$patch" | cut -f3) == src/installer/installer.sh ]] || continue
    patch --quiet --fuzz=0 --no-backup-if-mismatch "$work/script.sh" "$patch"
done

python - "$official" "$work/script.sh" "build/$arch/bedrock" "$work/released" src/slash-bedrock "$work/init" src/init/init "$work/installer.sh" <<'PY'
import gzip, hashlib, io, re, sys, tarfile
from pathlib import Path

official, patched, programs, released, scripts, released_init, init, output = sys.argv[1:]
begin, end = b"\n-----BEGIN TARBALL-----\n", b"\n-----END TARBALL-----\n"
script, rest = open(official, "rb").read().split(begin, 1)
packed = rest.rsplit(end, 1)[0]
# The release has an empty line after the gzip data.
old = gzip.GzipFile(fileobj=io.BytesIO(packed.removesuffix(b"\n"))).read()

def set_sum(script, data):
    line = b'\nTARBALL_SHA1SUM="%s"' % hashlib.sha1(data).hexdigest().encode()
    script, n = re.subn(rb'\nTARBALL_SHA1SUM="[0-9a-f]{40}"', line, script)
    assert n == 1, "the installer has no single TARBALL_SHA1SUM"
    return script

assert set_sum(script, old) == script, "the official installer's files don't match its checksum"

script = open(patched, "rb").read().removesuffix(b"\n")

# What to put in place of what's there: the programs, and the scripts a patch changed.
new_files = {f"bedrock/{name}": (None, (Path(programs) / name).read_bytes()) for name in ("libexec/etcfs", "libexec/crossfs", "libexec/bouncer", "bin/strat")}
if Path(released_init).read_bytes() != Path(init).read_bytes():
    new_files["sbin/init"] = Path(released_init).read_bytes(), Path(init).read_bytes()
for path in Path(released).rglob("*"):
    name = path.relative_to(released)
    if path.is_file() and not path.is_symlink():
        before, after = path.read_bytes(), (Path(scripts) / name).read_bytes()
        if before != after:
            new_files[f"bedrock/{name}"] = before, after

# The installer has the shared functions in it too. Bedrock's makefile leaves
# out the lines with "pipefail".
if "bedrock/share/common-code" in new_files:
    before, after = (b"".join(l for l in text.splitlines(True) if b"pipefail" not in l) for text in new_files["bedrock/share/common-code"])
    assert script.count(before) == 1, "the installer doesn't have Bedrock's shared functions as released"
    script = script.replace(before, after)

new, swapped = io.BytesIO(), set()
with tarfile.open(fileobj=io.BytesIO(old)) as a, tarfile.open(fileobj=new, mode="w", format=tarfile.GNU_FORMAT) as b:
    for entry in a:
        data = a.extractfile(entry) if entry.isreg() else None
        if entry.name in new_files:
            before, after = new_files[entry.name]
            assert before in (None, data.read()), f"{entry.name} isn't what this patches"
            assert entry.name not in swapped, f"{entry.name} is in there twice"
            entry.size, data = len(after), io.BytesIO(after)
            swapped.add(entry.name)
        b.addfile(entry, data)
assert swapped == set(new_files), f"the official installer has no {set(new_files) - swapped}"
new = new.getvalue()
with open(output, "wb") as f:
    f.write(set_sum(script, new) + begin + gzip.compress(new, mtime=0) + b"\n" + end.lstrip(b"\n"))
PY
install -Dm755 "$work/installer.sh" "$output.part"
mv "$output.part" "$output"
