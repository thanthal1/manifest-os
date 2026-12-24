#!/usr/bin/env bash
# Does this Bedrock installer's etcfs keep its files apart?
#
#   sudo iso/bedrock/test.sh INSTALLER.sh...
#
# Takes etcfs out of each installer and has it serve the /etc of a small root of
# its own, in its own mount and process namespaces, away from this system's. A
# dozen programs then use that /etc at once. Bedrock 0.7.31 as released fails
# this within seconds. When a new release passes, the patches here can go.
# Takes about 20 seconds; exit status 1 if anything went wrong.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
[[ $# -gt 0 && $EUID == 0 ]] || { sed -n '2,12s/^# \{0,1\}//p' "$0" >&2; exit 2; }

if [[ $1 != --in-namespace ]]; then
    failed=0
    for installer in "$@"; do
        root="$(mktemp -d /var/tmp/etcfs-test.XXXXXX)"
        sed -n '/^-----BEGIN TARBALL-----$/,/^-----END TARBALL-----$/p' "$installer" | sed '1d;$d' \
            | { gzip -dc 2>/dev/null || true; } | tar -x -C "$root" --strip-components=2 bedrock/libexec/etcfs
        echo "$installer:"
        unshare --mount --pid --fork --propagation private "$0" --in-namespace "$root" || failed=1
        rm -rf "${root:?}"
    done
    exit $failed
fi

root="$2"
shared="$root/bedrock/strata/bedrock"
mkdir -p "$root"/{etc/d,proc,dev,usr,tmp} "$shared/etc"
for link in bin lib lib64; do ln -s "usr/$link" "$root/$link"; done
for i in $(seq 200); do echo "local $i" > "$root/etc/l$i"; done
for i in $(seq 100); do echo "global $i" > "$shared/etc/g$i"; done
touch "$root"/etc/d/{1..30}
setfattr -n user.bedrock.stratum -v test "$root"
# Two mounts, as on Bedrock, so that a rename between them has to copy.
mount --bind "$shared" "$shared"
mount --bind -o ro /usr "$root/usr"
mount --rbind /dev "$root/dev"
mount -t proc proc "$root/proc"
cp "$here/hammer.py" "$root/"
exec chroot "$root" /usr/bin/bash -c '
    PATH=/usr/bin
    /etcfs -o allow_other /etc
    for _ in {1..50}; do mountpoint -q /etc && break; sleep 0.1; done
    mountpoint -q /etc || { echo "etcfs did not mount" >&2; exit 1; }
    for f in g{1..100} shared{0..20}; do echo "add_global /$f" > /etc/.bedrock-config-filesystem; done
    python3 /hammer.py /etc 9'
