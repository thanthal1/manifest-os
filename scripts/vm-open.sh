#!/usr/bin/env bash
# Boot a VM that a test left behind: scripts/vm-test.sh --keep, or an install
# done through scripts/vm-screenshot.sh --keep --disk.
#
#   scripts/vm-open.sh [--window] [RESULTS-DIR]    (default: the newest kept VM)
#
# Without --window it's the serial console in this terminal; Ctrl-A X quits.
# --window opens the VM's screen on the desktop, with 3D acceleration, for
# looking at an installed setup; close the window to stop it.
#
# The test installs' password is test1234 (vm-test.sh's account is tester).
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
window=0
dir=""
while (($#)); do
    case "$1" in
        --window) window=1 ;;
        -h | --help) sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) dir="$1" ;;
    esac
    shift
done
if [[ -z $dir ]]; then
    disk="$(ls -t "$repo"/audit-results/vm-test-*/disk.raw 2>/dev/null | head -n1 || true)"
    [[ -n $disk ]] || { echo "no kept VM: run scripts/vm-test.sh --keep first" >&2; exit 1; }
    dir="$(dirname "$disk")"
fi
disk="$dir/disk.raw"
[[ -f $disk ]] || disk="$dir/disk0.raw"
[[ -f $disk ]] || { echo "no disk.raw or disk0.raw in $dir" >&2; exit 1; }
if [[ -f $dir/qemu.pid ]] && kill -0 "$(cat "$dir/qemu.pid")" 2>/dev/null; then
    echo "that VM is still running: stop it first (scripts/vm-screenshot.sh --stop)" >&2; exit 1
fi

fw=()
if [[ -f $dir/vars.fd ]]; then
    fw=(-drive "if=pflash,format=raw,readonly=on,file=/usr/share/edk2/x64/OVMF_CODE.4m.fd"
        -drive "if=pflash,format=raw,file=$dir/vars.fd")
fi
if [[ -f $dir/factory-vars.fd ]]; then # vm-test.sh --secure-boot
    fw=(-machine "q35,smm=on" -global driver=cfi.pflash01,property=secure,value=on
        -drive "if=pflash,format=raw,readonly=on,file=$("$repo/scripts/vm-test/secure-boot.sh" get)/OVMF_CODE_4M.secboot.fd"
        -drive "if=pflash,format=raw,file=$dir/vars.fd")
fi
if ((window)); then
    screen=(-device virtio-vga-gl -display "gtk,gl=on,show-menubar=off" -device qemu-xhci -device usb-tablet
            -audiodev pipewire,id=snd -device intel-hda -device hda-duplex,audiodev=snd
            -serial "file:$dir/open.log" -qmp "unix:$dir/open.sock,server,nowait")
    echo "Booting $dir in a window"
else
    screen=(-nographic)
    echo "Booting $dir (Ctrl-A X quits)"
fi
exec qemu-system-x86_64 -enable-kvm -cpu host -m 4096 -smp 4 -name "Manifest OS" "${screen[@]}" \
    -nic user,model=virtio-net-pci "${fw[@]}" \
    -drive "file=$disk,if=none,id=target,format=raw" \
    -device virtio-blk-pci,drive=target,serial=manifest-target
