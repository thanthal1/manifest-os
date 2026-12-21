#!/usr/bin/env bash
# Boot a VM that scripts/vm-test.sh --keep left behind, on its serial console in
# this terminal: log in as tester / test1234. Ctrl-A X quits QEMU.
#
#   scripts/vm-open.sh [RESULTS-DIR]    (default: the newest kept VM)
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
dir="${1:-}"
if [[ -z $dir ]]; then
    disk="$(ls -t "$repo"/audit-results/vm-test-*/disk.raw 2>/dev/null | head -n1 || true)"
    [[ -n $disk ]] || { echo "no kept VM: run scripts/vm-test.sh --keep first" >&2; exit 1; }
    dir="$(dirname "$disk")"
fi
[[ -f $dir/disk.raw ]] || { echo "no disk.raw in $dir" >&2; exit 1; }

fw=()
if [[ $dir == *-uefi ]]; then
    fw=(-drive "if=pflash,format=raw,readonly=on,file=/usr/share/edk2/x64/OVMF_CODE.4m.fd"
        -drive "if=pflash,format=raw,file=$dir/vars.fd")
fi
echo "Booting $dir (log in as tester / test1234; Ctrl-A X quits)"
exec qemu-system-x86_64 -enable-kvm -cpu host -m 4096 -smp 4 -nographic \
    -nic user,model=virtio-net-pci "${fw[@]}" \
    -drive "file=$dir/disk.raw,if=none,id=target,format=raw" \
    -device virtio-blk-pci,drive=target,serial=manifest-target
