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

# The target disk is the one scripts/vm-test.sh gave the serial manifest-target.
disk="$(readlink -f /dev/disk/by-id/virtio-manifest-target 2>/dev/null || true)"
rc=1
if [[ ! -b $disk ]]; then
    echo "couldn't find the target disk (serial manifest-target)"
    lsblk -o NAME,SIZE,SERIAL
elif curl -fsS --retry 5 --retry-connrefused "$base/manifest.json" -o /root/vm-test.json; then
    manifest-os provision /root/vm-test.json --disk "$disk" \
        --user tester --password test1234 --hostname vmtest --no-reboot
    rc=$?
else
    echo "couldn't fetch $base/manifest.json"
fi
echo "INSTALL_EXIT=$rc"
sync
umount -R /mnt 2>/dev/null || true
poweroff
