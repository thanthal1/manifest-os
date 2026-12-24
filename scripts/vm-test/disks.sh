#!/usr/bin/env bash
# Installing beside another system, the disk's part alone: in the live system
# of the newest ISO, make a Windows and a Linux disk, go through what must be
# refused, make room on each, and check that nothing of theirs changed. Takes
# about two minutes, and no network. scripts/vm-test.sh --beside does a whole
# install.
#
#   scripts/vm-test/disks.sh
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)" repo="$(cd "$(dirname "$0")/../.." && pwd)"
out="$repo/audit-results/disks-$(date +%Y%m%d-%H%M%S)"
mkdir -p "$out/http"
(cd "$repo" && cargo build --quiet --example disk-stage --bin manifest-os)
cp "$repo/target/debug/examples/disk-stage" "$repo/target/debug/manifest-os" "$here/neighbour.sh" "$here/disks-run.sh" "$out/http/"
iso="$(ls -t "$repo"/iso/out/*.iso | head -n1)"
bsdtar -xf "$iso" -C "$out" arch/boot/x86_64/vmlinuz-linux arch/boot/x86_64/initramfs-linux.img
label="$(dd if="$iso" bs=1 skip=32808 count=32 status=none | tr -d ' ')"
truncate -s 43G "$out/windows.raw" "$out/linux.raw"
cp /usr/share/edk2/x64/OVMF_VARS.4m.fd "$out/vars.fd"
port="$(python3 -I -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')"
python3 -I -m http.server "$port" --bind 127.0.0.1 --directory "$out/http" >"$out/http.log" 2>&1 &
server=$!
trap 'kill "$server" 2>/dev/null; rm -f "${out:?}/windows.raw" "${out:?}/linux.raw"' EXIT
timeout 600 qemu-system-x86_64 -enable-kvm -cpu host -m 2048 -smp 4 -display none -no-reboot -nic user,model=virtio-net-pci \
    -drive if=pflash,format=raw,readonly=on,file=/usr/share/edk2/x64/OVMF_CODE.4m.fd -drive "if=pflash,format=raw,file=$out/vars.fd" \
    -drive "file=$out/windows.raw,if=none,id=w,format=raw,cache=unsafe" -device virtio-blk-pci,drive=w,serial=windows \
    -drive "file=$out/linux.raw,if=none,id=l,format=raw,cache=unsafe" -device virtio-blk-pci,drive=l,serial=linux \
    -drive "file=$iso,if=virtio,format=raw,readonly=on" -serial "file:$out/serial.log" \
    -kernel "$out/arch/boot/x86_64/vmlinuz-linux" -initrd "$out/arch/boot/x86_64/initramfs-linux.img" \
    -append "archisobasedir=arch archisolabel=$label script=http://10.0.2.2:$port/disks-run.sh console=tty0 console=ttyS0,115200" || true
got="$(tr -d '\r' <"$out/serial.log" | grep -a '^RESULT\|^NEIGHBOUR unharmed\|^DISKS_END')"
want="RESULT hibernated refused
RESULT dirty refused
RESULT too-big refused
NEIGHBOUR unharmed=yes
RESULT failed ok
RESULT partitions 4
NEIGHBOUR unharmed=yes
RESULT windows ok
NEIGHBOUR unharmed=yes
RESULT linux ok
NEIGHBOUR unharmed=yes
RESULT free ok
NEIGHBOUR unharmed=yes
DISKS_END"
echo "$got"
if [[ $got == "$want" ]]; then echo "PASS: $out"; else echo "FAIL: $out/serial.log"; exit 1; fi
