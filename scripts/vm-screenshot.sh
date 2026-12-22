#!/usr/bin/env bash
# Boot the newest ISO in a VM, live (no install), and take screenshots of the
# graphical installer through QEMU's monitor, pressing keys in between.
#
#   scripts/vm-screenshot.sh [--wait SECONDS] [KEYS...]
#
# Takes shot-0.png once the session has had --wait seconds (default 90) to
# start, then for each KEYS argument presses those keys and takes the next
# shot. An argument holds QEMU key names separated by '+' for a chord or ','
# for a sequence: `tab,tab,ret` or `alt+left`.
#
#   scripts/vm-screenshot.sh ret          # the welcome page, then Install
#
# Shots go to audit-results/vm-shots-<time>/. Needs qemu with KVM, bsdtar,
# python3 and edk2-ovmf. Build the ISO first (scripts/vm-test.sh builds it).
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
wait=90
keys=()
while (($#)); do
    case "$1" in
        --wait) wait="$2"; shift ;;
        -h | --help) sed -n '2,16p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) keys+=("$1") ;;
    esac
    shift
done

iso="$(ls -t "$repo"/iso/out/*.iso 2>/dev/null | head -n1 || true)"
[[ -f $iso ]] || { echo "no ISO in iso/out/: build one first" >&2; exit 1; }
out="$repo/audit-results/vm-shots-$(date +%Y%m%d-%H%M%S)"
mkdir -p "$out"
bsdtar -xf "$iso" -C "$out" arch/boot/x86_64/vmlinuz-linux arch/boot/x86_64/initramfs-linux.img
label="$(dd if="$iso" bs=1 skip=32808 count=32 status=none | tr -d ' ')"
cp /usr/share/edk2/x64/OVMF_VARS.4m.fd "$out/vars.fd"

qemu-system-x86_64 -enable-kvm -cpu host -m 4096 -smp 4 -display none \
    -device virtio-vga -nic user,model=virtio-net-pci \
    -drive "if=pflash,format=raw,readonly=on,file=/usr/share/edk2/x64/OVMF_CODE.4m.fd" \
    -drive "if=pflash,format=raw,file=$out/vars.fd" \
    -drive "file=$iso,if=virtio,format=raw,readonly=on" \
    -kernel "$out/arch/boot/x86_64/vmlinuz-linux" \
    -initrd "$out/arch/boot/x86_64/initramfs-linux.img" \
    -append "archisobasedir=arch archisolabel=$label console=ttyS0,115200 console=tty0" \
    -serial "file:$out/serial.log" -qmp "unix:$out/qmp.sock,server,nowait" &
vm=$!
trap 'kill "$vm" 2>/dev/null || true' EXIT

echo "booting $iso; shots in $out"
python3 -I - "$out" "$wait" "${keys[@]}" <<'PY'
import json, socket, sys, time
out, wait, keys = sys.argv[1], float(sys.argv[2]), sys.argv[3:]
for _ in range(100):
    try:
        s = socket.socket(socket.AF_UNIX); s.connect(f"{out}/qmp.sock"); break
    except OSError:
        time.sleep(0.2)
f = s.makefile("rw")
def cmd(name, **args):
    f.write(json.dumps({"execute": name, "arguments": args}) + "\n"); f.flush()
    while True:
        r = json.loads(f.readline())
        if "return" in r or "error" in r:
            return r
json.loads(f.readline()); cmd("qmp_capabilities")
time.sleep(wait)
def shot(i):
    path = f"{out}/shot-{i}.png"
    r = cmd("screendump", filename=path, format="png")
    print(path if "return" in r else f"screendump failed: {r}")
shot(0)
for i, k in enumerate(keys, 1):
    for chord in k.split(","):
        cmd("send-key", keys=[{"type": "qcode", "data": key} for key in chord.split("+")])
        time.sleep(0.4)
    time.sleep(2.5)
    shot(i)
PY
