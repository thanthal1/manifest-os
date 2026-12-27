#!/usr/bin/env bash
# Boot the newest ISO in a VM, live (no install), and take screenshots of the
# graphical installer, acting on it in between.
#
#   scripts/vm-screenshot.sh [--wait SECONDS] [--no-net] [ACTIONS...]
#
# Takes shot-0.png once the session has had --wait seconds (default 90) to
# start, then does each action in turn and takes the next shot after it.
# An action is one of:
#
#   ret | tab,tab,ret | alt+left   keys: QEMU key names, '+' for a chord and
#                                  ',' for a sequence
#   click:X,Y                      a left click at X,Y in the screenshot's
#                                  coordinates (1280x800)
#   scroll:X,Y,N                   turn the mouse wheel N notches at X,Y
#                                  (down; a negative N scrolls up)
#   type:TEXT                      type letters, digits, spaces and - _ . @
#   wait:SECONDS                   wait, then take the shot
#   exec:COMMAND                   run COMMAND as root inside the VM (through
#                                  the guest agent) and print its output
#   put:LOCAL=REMOTE               copy a file into the VM (mode 0755), e.g. a
#                                  new /usr/local/bin/manifest-gui (the ISO's
#                                  copy); then restart-gui runs it
#   restart-gui                    start the graphical installer again
#
# --keep leaves the VM running after the actions; then --send ACTIONS... does
# more actions on it (shots keep counting), and --stop powers it off. Use it
# to work through pages one look at a time without booting again.
#
# --no-net boots without a network card, to see the offline pages.
# --disk SIZE[:BUS] adds a blank disk (BUS is nvme, usb or virtio, the
# default); repeat it for more. Device names follow the order the disks are
# found in, so the ISO isn't always /dev/vda.
#
#   scripts/vm-screenshot.sh ret                 # welcome, then Install
#   scripts/vm-screenshot.sh --no-net 'exec:modprobe mac80211_hwsim' ret
#
# Shots and each exec's output go to audit-results/vm-shots-<time>/. Needs
# qemu with KVM, bsdtar, python3 and edk2-ovmf. Build the ISO first
# (scripts/vm-test.sh builds it).
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
wait=90
nic=(-nic user,model=virtio-net-pci)
actions=()
disks=()
keep=false send=false
current="$repo/audit-results/vm-current"
while (($#)); do
    case "$1" in
        --wait) wait="$2"; shift ;;
        --keep) keep=true ;;
        --send) send=true ;;
        --stop)
            [[ -f $current ]] && kill "$(cat "$(cat "$current")/qemu.pid")" 2>/dev/null && echo "stopped"
            rm -f "$current"; exit 0 ;;
        --no-net) nic=(-nic none) ;;
        --disk) disks+=("$2"); shift ;;
        -h | --help) sed -n '2,40p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) actions+=("$1") ;;
    esac
    shift
done

if $send; then
    [[ -f $current ]] || { echo "no VM kept running: start one with --keep" >&2; exit 1; }
    out="$(cat "$current")"
    kill -0 "$(cat "$out/qemu.pid")" 2>/dev/null || { echo "the kept VM has stopped" >&2; rm -f "$current"; exit 1; }
    first=$(find "$out" -maxdepth 1 -name 'shot-*.png' | wc -l)
    wait=0
else
first=0
iso="$(ls -t "$repo"/iso/out/*.iso 2>/dev/null | head -n1 || true)"
[[ -f $iso ]] || { echo "no ISO in iso/out/: build one first" >&2; exit 1; }
out="$repo/audit-results/vm-shots-$(date +%Y%m%d-%H%M%S)"
mkdir -p "$out"
bsdtar -xf "$iso" -C "$out" arch/boot/x86_64/vmlinuz-linux arch/boot/x86_64/initramfs-linux.img
label="$(dd if="$iso" bs=1 skip=32808 count=32 status=none | tr -d ' ')"
cp /usr/share/edk2/x64/OVMF_VARS.4m.fd "$out/vars.fd"

# Blank disks to install to (sparse files, so they cost nothing).
disk_args=()
for i in "${!disks[@]}"; do
    size="${disks[$i]%%:*}" bus="${disks[$i]#*:}"
    [[ $bus == "${disks[$i]}" ]] && bus=virtio
    truncate -s "$size" "$out/disk$i.raw"
    disk_args+=(-drive "file=$out/disk$i.raw,if=none,id=disk$i,format=raw")
    case "$bus" in
        nvme) disk_args+=(-device "nvme,drive=disk$i,serial=manifest$i") ;;
        usb) disk_args+=(-device "usb-storage,drive=disk$i,removable=on") ;;
        virtio) disk_args+=(-device "virtio-blk-pci,drive=disk$i") ;;
        *) echo "unknown disk bus: $bus (nvme, usb or virtio)" >&2; exit 1 ;;
    esac
done

qemu-system-x86_64 -enable-kvm -cpu host -m 4096 -smp 4 -display none \
    -device virtio-vga -device qemu-xhci -device usb-tablet "${nic[@]}" \
    -drive "if=pflash,format=raw,readonly=on,file=/usr/share/edk2/x64/OVMF_CODE.4m.fd" \
    -drive "if=pflash,format=raw,file=$out/vars.fd" \
    -drive "file=$iso,if=virtio,format=raw,readonly=on" "${disk_args[@]}" \
    -kernel "$out/arch/boot/x86_64/vmlinuz-linux" \
    -initrd "$out/arch/boot/x86_64/initramfs-linux.img" \
    -append "archisobasedir=arch archisolabel=$label console=ttyS0,115200 console=tty0" \
    -device virtio-serial \
    -chardev "socket,path=$out/qga.sock,server=on,wait=off,id=qga0" \
    -device virtserialport,chardev=qga0,name=org.qemu.guest_agent.0 \
    -serial "file:$out/serial.log" -qmp "unix:$out/qmp.sock,server,nowait" \
    -daemonize -pidfile "$out/qemu.pid"
if $keep; then
    echo "$out" > "$current"
else
    trap 'kill "$(cat "$out/qemu.pid")" 2>/dev/null || true' EXIT
fi
echo "booting $iso; shots in $out"
fi

python3 -I - "$out" "$wait" "$first" "${actions[@]}" <<'PY'
import base64, json, socket, sys, time
out, wait, first, actions = sys.argv[1], float(sys.argv[2]), int(sys.argv[3]), sys.argv[4:]

def connect(path):
    for _ in range(100):
        try:
            s = socket.socket(socket.AF_UNIX); s.connect(path)
            s.settimeout(120)  # a guest agent that never answers mustn't hang the run
            return s.makefile("rw")
        except OSError:
            time.sleep(0.2)
    raise SystemExit(f"couldn't connect to {path}")

def call(f, name, **args):
    f.write(json.dumps({"execute": name, "arguments": args}) + "\n"); f.flush()
    while True:
        r = json.loads(f.readline())
        if "return" in r or "error" in r:
            return r

qmp = connect(f"{out}/qmp.sock")
json.loads(qmp.readline()); call(qmp, "qmp_capabilities")
time.sleep(wait)

def shot(i):
    path = f"{out}/shot-{i}.png"
    r = call(qmp, "screendump", filename=path, format="png")
    print(path if "return" in r else f"screendump failed: {r}")

def keys(chords):
    for chord in chords:
        call(qmp, "send-key", keys=[{"type": "qcode", "data": k} for k in chord])
        time.sleep(0.15)

def typed(text):
    names = {" ": "spc", "-": "minus", "_": "minus", ".": "dot", "@": "2"}
    shifted = set("_@") | {c for c in text if c.isupper()}
    for c in text:
        k = names.get(c, c.lower())
        keys([["shift", k] if c in shifted else [k]])

def point(x, y):
    # usb-tablet is absolute: 0..32767 across the 1280x800 screen.
    ax, ay = int(x * 32767 / 1280), int(y * 32767 / 800)
    move = [{"type": "abs", "data": {"axis": "x", "value": ax}}, {"type": "abs", "data": {"axis": "y", "value": ay}}]
    call(qmp, "input-send-event", events=move)
    time.sleep(0.1)

def press(button, times=1):
    for _ in range(times):
        for down in (True, False):
            call(qmp, "input-send-event", events=[{"type": "btn", "data": {"down": down, "button": button}}])
            time.sleep(0.05)

def click(x, y):
    point(x, y)
    press("left")

def scroll(x, y, ticks):
    point(x, y)
    press("wheel-down" if ticks > 0 else "wheel-up", abs(int(ticks)))

qga = None
def guest(command, n):
    global qga
    if qga is None:
        qga = connect(f"{out}/qga.sock")
        call(qga, "guest-sync", id=1)
    r = call(qga, "guest-exec", path="/bin/sh", arg=["-c", command], **{"capture-output": True})
    if "error" in r:
        raise SystemExit(f"guest-exec failed: {r}")
    pid = r["return"]["pid"]
    while True:
        st = call(qga, "guest-exec-status", pid=pid)["return"]
        if st.get("exited"):
            break
        time.sleep(0.5)
    text = "".join(base64.b64decode(st.get(k, "")).decode(errors="replace") for k in ("out-data", "err-data"))
    with open(f"{out}/exec-{n}.txt", "w") as f:
        f.write(f"$ {command}\n{text}exit {st.get('exitcode')}\n")
    print(f"exec ({st.get('exitcode')}): {command}\n" + "".join("  " + l + "\n" for l in text.splitlines()))

def put(local, remote):
    global qga
    if qga is None:
        qga = connect(f"{out}/qga.sock")
        call(qga, "guest-sync", id=1)
    h = call(qga, "guest-file-open", path=remote + ".new", mode="w")["return"]
    with open(local, "rb") as f:
        while chunk := f.read(1 << 20):
            call(qga, "guest-file-write", handle=h, **{"buf-b64": base64.b64encode(chunk).decode()})
    call(qga, "guest-file-close", handle=h)
    guest(f"chmod 755 '{remote}.new' && mv '{remote}.new' '{remote}' && ls -la '{remote}'", "put")

# The live ISO's own launch (.zlogin), on the first console.
RESTART_GUI = (
    "pkill -x manifest-gui; pkill -x cage; sleep 1; "
    "export XDG_RUNTIME_DIR=/run/user/0 WLR_RENDERER=pixman WLR_NO_HARDWARE_CURSORS=1 "
    "GSK_RENDERER=cairo GDK_BACKEND=wayland LIBSEAT_BACKEND=seatd MANIFEST_OS_KIOSK=1; "
    "setsid cage -s -- manifest-gui </dev/tty1 >/var/log/manifest-gui.log 2>&1 & sleep 4; pgrep -a cage"
)

if first == 0 or not actions:
    shot(first)
    first += 1
for i, a in enumerate(actions, first):
    kind, _, arg = a.partition(":")
    if kind == "click":
        click(*map(float, arg.split(",")))
    elif kind == "scroll":
        scroll(*map(float, arg.split(",")))
    elif kind == "type":
        typed(arg)
    elif kind == "wait":
        time.sleep(float(arg))
    elif kind == "exec":
        guest(arg, i)
    elif kind == "put":
        put(*arg.split("=", 1))
    elif a == "restart-gui":
        guest(RESTART_GUI, i)
    else:
        keys([chord.split("+") for chord in a.split(",")])
    time.sleep(2.5)
    shot(i)
PY
