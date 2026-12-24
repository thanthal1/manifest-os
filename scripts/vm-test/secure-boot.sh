#!/usr/bin/env bash
# Firmware with Secure Boot, for vm-test.sh --secure-boot. It has Microsoft's
# certificates, as a real computer does.
#
#   secure-boot.sh get                 fetch what's needed, once; prints where the firmware is
#   secure-boot.sh on|off FROM TO      copy firmware settings, with Secure Boot on or off
#   secure-boot.sh approve MONITOR LOG CODE
#                                      type what the person does at the blue screen
#
# The firmware is Debian's: Arch's comes without the certificates. virt-fw-vars,
# which changes its settings, is from PyPI (virt-firmware). Both are only for the
# test, and stay in audit-results/secure-boot-tools.
set -euo pipefail
tools="$(cd "$(dirname "$0")/../.." && pwd)/audit-results/secure-boot-tools"
deb=ovmf-generic_2026.11+ds-1_all.deb

case "$1" in
    get)
        if [[ ! -d $tools/usr/share/OVMF ]]; then
            mkdir -p "$tools"
            curl -fsSL --retry 3 -o "$tools/$deb" "https://deb.debian.org/debian/pool/main/e/edk2/$deb" ||
                curl -fsSL --retry 3 -o "$tools/$deb" "https://snapshot.debian.org/archive/debian/20261220T000000Z/pool/main/e/edk2/$deb"
            bsdtar -xOf "$tools/$deb" 'data.tar.*' | bsdtar -xf - -C "$tools"
        fi
        if [[ ! -x $tools/venv/bin/virt-fw-vars ]]; then
            python3 -m venv "$tools/venv"
            "$tools/venv/bin/pip" -q install virt-firmware >&2
        fi
        echo "$tools/usr/share/OVMF" ;;
    on | off)
        [[ $1 == on ]] && set_to=--set-true || set_to=--set-false
        "$tools/venv/bin/virt-fw-vars" -i "$2" $set_to SecureBootEnable -o "$3.new" >/dev/null 2>&1
        mv "$3.new" "$3" ;;
    approve)
        python3 -I - "$2" "$3" "$4" <<'PY'
import socket, sys, time
monitor, log, code = sys.argv[1:]
def seen(text, seconds):
    end = time.time() + seconds
    while time.time() < end:
        if text in open(log, "rb").read(): return True
        time.sleep(0.5)
    sys.exit(f"the blue screen never said {text.decode()!r}")
def press(*keys):
    for key in keys:
        s.sendall(f"sendkey {key}\n".encode()); time.sleep(0.3)
    time.sleep(1)
seen(b"Enroll MOK", 60)
s = socket.socket(socket.AF_UNIX); s.connect(monitor); time.sleep(12)  # longer than it waits by itself
press("down", "ret"); seen(b"View key 0", 5)
press("down", "ret"); seen(b"Enroll the key", 5)
press("down", "ret"); seen(b"Password", 5)
press(*code, "ret"); seen(b"Reboot", 5)
press("ret")
PY
        ;;
esac
