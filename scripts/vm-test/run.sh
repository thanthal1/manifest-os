#!/usr/bin/env bash
# Runs inside the live ISO during scripts/vm-test.sh, through archiso's
# `script=` boot option. Fetches the test manifest from the host, installs to
# the VM's blank disk with `manifest-os provision`, reports the exit code on
# the serial console, and powers off.
set -uo pipefail
exec > >(tee -a /dev/ttyS0) 2>&1

echo MANIFEST_VM_INSTALL_BEGIN
# The script= URL's directory also serves the manifest.
url="$(tr ' ' '\n' < /proc/cmdline | sed -n 's/^script=//p')"
base="${url%/*}"

# pacman-init (the live keyring) and the network may still be starting.
systemctl is-system-running --wait >/dev/null 2>&1 || true

# Packages kept from earlier tests, unless vm-test.sh ran with --fresh. The
# installer copies what's in this folder into the new system's cache. The
# host's folder is mounted over it, since the live system's own is in memory.
modprobe 9pnet_virtio 2>/dev/null || true
if mount -t 9p -o trans=virtio,version=9p2000.L,msize=512000 pkgcache /mnt 2>/dev/null; then
    cp -n /var/cache/pacman/pkg/*.pkg.tar.* /mnt/ 2>/dev/null || true
    umount /mnt
    mount -t 9p -o trans=virtio,version=9p2000.L,msize=512000 pkgcache /var/cache/pacman/pkg
    echo "using $(ls /var/cache/pacman/pkg/*.zst | wc -l) packages from earlier runs"
fi

# The target disk is the one scripts/vm-test.sh gave the serial manifest-target.
disk="$(readlink -f /dev/disk/by-id/virtio-manifest-target 2>/dev/null || true)"
rc=1
if [[ ! -b $disk ]]; then
    echo "couldn't find the target disk (serial manifest-target)"
    lsblk -o NAME,SIZE,SERIAL
elif curl -fsS --retry 5 --retry-connrefused "$base/manifest.json" -o /root/vm-test.json &&
    storage="$(curl -fsS "$base/storage.json")"; then
    # Install the way every front-end does (docs/front-ends.md): a plan in,
    # progress events out. vm-test.sh checks the events it reads back here.
    install -m600 /dev/null /root/plan.json
    cat > /root/plan.json <<EOF
{"disk": "$disk", "storage": $storage, "manifest": "/root/vm-test.json",
 "account": {"username": "tester", "password": "test1234", "full_name": "Test User"}, "hostname": "vmtest",
 "answers": {"system.timezone": "Europe/Dublin", "system.keyboard": "gb"}}
EOF
    # Each log line gets the seconds since the install began, so a slow
    # spot in the log shows itself.
    start=$SECONDS
    manifest-os provision --plan /root/plan.json --events /root/events.jsonl --no-reboot 2>&1 |
        while IFS= read -r line; do printf '[+%5d s] %s\n' "$((SECONDS - start))" "$line"; done
    rc=${PIPESTATUS[0]}
    rm -f /root/plan.json
    sed 's/^/EVENT /' /root/events.jsonl
else
    echo "couldn't fetch $base/manifest.json"
fi
# Keep what this install downloaded for the next one.
if ((rc == 0)) && mountpoint -q /var/cache/pacman/pkg; then
    cp -n /mnt/var/cache/pacman/pkg/*.pkg.tar.* /var/cache/pacman/pkg/ 2>/dev/null || true
fi
echo "INSTALL_EXIT=$rc"
sync
umount -R /mnt 2>/dev/null || true
poweroff
