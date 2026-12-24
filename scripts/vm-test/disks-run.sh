#!/usr/bin/env bash
# Runs inside the live ISO for scripts/vm-test/disks.sh.
set -uo pipefail
exec > >(tee -a /dev/ttyS0) 2>&1
url="$(tr ' ' '\n' < /proc/cmdline | sed -n 's/^script=//p')"
for f in disk-stage manifest-os neighbour.sh; do
    curl -fsS --retry 5 --retry-connrefused "${url%/*}/$f" -o "/tmp/$f" && chmod +x "/tmp/$f"
done
win="$(readlink -f /dev/disk/by-id/virtio-windows)" lin="$(readlink -f /dev/disk/by-id/virtio-linux)"

try() { # NAME PLAN [undo]
    echo "$2" >/run/plan.json
    echo "=== $1"
    if /tmp/disk-stage /run/plan.json "${@:3}" 2>&1; then echo "RESULT $1 ok"; else echo "RESULT $1 refused"; fi
}
layout() { lsblk -no NAME,SIZE,TYPE,FSTYPE,MOUNTPOINTS "$1"; df -h /mnt | tail -n1; }
clear_up() { umount -R /mnt 2>/dev/null; swapoff -a; dmsetup remove_all 2>/dev/null; }
part() { [[ $1 == *[0-9] ]] && echo "${1}p$2" || echo "$1$2"; }

time bash /tmp/neighbour.sh make windows "$win"
/tmp/manifest-os disks
C="$(part "$win" 3)"

# Windows hibernated, as "Shut down" leaves it.
mkdir -p /run/c; mount "$C" /run/c; { printf hibr; head -c 1M /dev/zero; } >/run/c/hiberfil.sys; umount /run/c
try hibernated '{"disk":"'"$win"'","manifest":"x","alongside":{"shrink":"'"$C"'","gb":22}}'
mount "$C" /run/c; unlink /run/c/hiberfil.sys; umount /run/c
# And marked for a check, as a crash leaves it: the dirty bit in $Volume's
# flags (record 3 of the file table, attribute 0x70).
python3 -I - "$C" <<'PY'
import struct, sys
with open(sys.argv[1], "r+b") as f:
    b = f.read(512)
    cluster = struct.unpack_from("<H", b, 11)[0] * b[13]
    for table in struct.unpack_from("<QQ", b, 48):
        at = table * cluster + 3 * 1024
        f.seek(at); r = bytearray(f.read(1024)); o = struct.unpack_from("<H", r, 20)[0]
        while struct.unpack_from("<I", r, o)[0] != 0x70:
            o += struct.unpack_from("<I", r, o + 4)[0]
        r[o + struct.unpack_from("<H", r, o + 20)[0] + 10] |= 1
        f.seek(at); f.write(r)
PY
try dirty '{"disk":"'"$win"'","manifest":"x","alongside":{"shrink":"'"$C"'","gb":22}}'
ntfsfix -d "$C" >/dev/null
try too-big '{"disk":"'"$win"'","manifest":"x","alongside":{"shrink":"'"$C"'","gb":39}}'
bash /tmp/neighbour.sh check "$win"
# An install that fails takes its partitions away, and leaves the room it made
# for the next one.
time try failed '{"disk":"'"$win"'","manifest":"x","alongside":{"shrink":"'"$C"'","gb":24},"storage":{"swap_gb":2,"passphrase":"unlock this disk"}}' undo
layout "$win"
echo "RESULT partitions $(lsblk -lno TYPE "$win" | grep -c part)"
bash /tmp/neighbour.sh check "$win"
time try windows '{"disk":"'"$win"'","manifest":"x","alongside":{},"storage":{"swap_gb":2,"passphrase":"unlock this disk"}}'
layout "$win"; clear_up
bash /tmp/neighbour.sh check "$win"

bash /tmp/neighbour.sh make linux "$lin"
/tmp/manifest-os disks | sed -n "\\|^$lin|,\$p"
L="$(part "$lin" 2)"
try linux '{"disk":"'"$lin"'","manifest":"x","alongside":{"shrink":"'"$L"'","gb":22}}'
layout "$lin"; clear_up
bash /tmp/neighbour.sh check "$lin"
# Into free space, as when Windows itself made its drive smaller.
sfdisk -q --delete "$lin" 3 4; udevadm settle
try free '{"disk":"'"$lin"'","manifest":"x","alongside":{},"storage":{"filesystem":"xfs"}}'
layout "$lin"; clear_up
bash /tmp/neighbour.sh check "$lin"
echo DISKS_END
sync; poweroff
