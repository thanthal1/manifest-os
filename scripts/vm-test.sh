#!/usr/bin/env bash
# The test loop, in one command:
#
#   1. build both binaries and the ISO (the ISO build needs sudo)
#   2. boot the ISO in QEMU and install Manifest OS onto a blank disk,
#      unattended, with scripts/vm-test/manifest.json
#   3. boot the installed disk, where the first boot finishes Bedrock's
#      conversion, and read the check the test manifest installed
#   4. on UEFI, boot it again with blank firmware settings, as in another
#      computer: the fallback loader has to start it
#   5. print PASS or FAIL
#
#   scripts/vm-test.sh [--bios] [--no-build | --no-iso] [--manifest FILE] [--storage JSON]
#                      [--base debian|ubuntu|fedora|opensuse] [--beside windows|linux] [--secure-boot] [--wifi] [--engine DIR] [--fresh] [--keep] [--profile]
#
#   --bios          legacy BIOS instead of UEFI
#   --no-build      reuse the newest ISO in iso/out/
#   --no-iso        reuse it with freshly built programs and Bedrock put on it,
#                   which is much quicker when nothing else on the ISO changed
#   --manifest FILE install FILE, such as a bundled setup, with the test
#                   manifest's checks added to it
#   --storage JSON  lay the disk out like this: the plan's `storage`
#                   (docs/front-ends.md). A passphrase is typed at each boot:
#                   --storage '{"passphrase":"unlock this disk","swap_gb":2}'
#   --base DISTRO   build the system on DISTRO: the plan's `base`, for a manifest
#                   that doesn't say one itself.
#                   Its packages come from audit-results/DISTRO-cache, once
#                   they've been downloaded (scripts/vm-test/serve.py)
#   --beside KIND   put another system on the disk first, and install beside it.
#                   It must come through unharmed, and start from the boot
#                   menu. (scripts/vm-test/disks.sh tests only the disk's part)
#   --secure-boot   install with Secure Boot off and the plan's `secure_boot`, then
#                   turn it on: the key is approved on the blue screen, with the
#                   code the installer gave, and everything after starts that way
#   --wifi          the VM has simulated Wi-Fi and nothing else: the live system
#                   joins it, and the installed one has to by itself
#                   (scripts/vm-test/air.sh)
#   --engine DIR    build with the engine in DIR instead of the pinned one, to
#                   test an engine change before pushing it
#   --fresh         download every package. Otherwise they come from
#                   audit-results/pkg-cache, which keeps those of earlier runs
#                   and which scripts/cache-packages.py fills ahead of time. Its
#                   package lists are used too, unless they're over 3 days old
#   --profile       write down what the install was busy with, or waited for, four
#                   times a second: scripts/vm-test/profile.py sums it up in profile.txt
#   --keep          keep the VM disk image afterwards; open it with scripts/vm-open.sh
#
# Results, serial logs and (with --keep) the disk go to
# audit-results/vm-test-<time>-<firmware>/. Needs qemu with KVM, bsdtar and
# python3; UEFI also needs edk2-ovmf.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
here="$repo/scripts/vm-test"
firmware=uefi
build=1 iso=1
manifest="$here/manifest.json"
keep=0
storage='{}'
engine=""
beside=""
base=arch
secure=0
wifi=0
profile=0
cache="$repo/audit-results/pkg-cache"
while (($#)); do
    case "$1" in
        --bios) firmware=bios ;;
        --no-build) build=0 ;;
        --no-iso) iso=0 ;;
        --manifest) manifest="$(realpath "$2")"; shift ;;
        --storage) storage="$2"; shift ;;
        --base) base="$2"; shift ;;
        --beside) beside="$2"; shift ;;
        --secure-boot) secure=1 ;;
        --wifi) wifi=1 ;;
        --engine) engine="$(realpath "$2")"; shift ;;
        --fresh) cache="" ;;
        --keep) keep=1 ;;
        --profile) profile=1 ;;
        -h | --help) sed -n '2,49p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
    shift
done

out="$repo/audit-results/vm-test-$(date +%Y%m%d-%H%M%S)-$firmware"
mkdir -p "$out/http"
# A field of the storage plan, empty if it isn't set.
stored() { python3 -I -c 'import json,sys; v=json.loads(sys.argv[1]).get(sys.argv[2]); print("" if v is None else v)' "$storage" "$1"; }
passphrase="$(stored passphrase)" filesystem="$(stored filesystem)"
# Left out, it follows from the restore points the base manifest asks for: btrfs
# alone on UEFI, else ext4, and ext4 for a manifest that turns them off.
if [[ -z $filesystem ]]; then
    if [[ $firmware == uefi && -z $beside ]] && ! grep -q '"restore_points": *0' "$manifest"; then filesystem=btrfs; else filesystem=ext4; fi
fi
printf '%s\n' "$storage" >"$out/http/storage.json"
case "$beside" in
    "") ;;
    windows | linux)
        [[ $firmware == uefi ]] || { echo "--beside needs UEFI" >&2; exit 2; }
        echo "$beside" >"$out/http/beside"
        cp "$here/neighbour.sh" "$out/http/" ;;
    *) echo "--beside takes windows or linux" >&2; exit 2 ;;
esac
if ((secure)); then
    [[ $firmware == uefi ]] || { echo "--secure-boot needs UEFI" >&2; exit 2; }
    echo '"secure_boot": true,' >"$out/http/secure-boot"
fi
if ((wifi)); then
    # With what has to be escaped in one place or another.
    ssid='Café; 5' wifi_password=' two\horse battery "5"'
    printf '%s' "$ssid" >"$out/http/wifi-name"
    printf '%s\n' "$wifi_password" >"$out/http/wifi-password"
    python3 -I -c 'import hashlib,sys; print(hashlib.pbkdf2_hmac("sha1", sys.argv[2].encode(), sys.argv[1].encode(), 4096, 32).hex())' \
        "$ssid" "$wifi_password" >"$out/http/wifi-key"
    cp "$here/air.sh" "$out/http/"
fi
step() { printf '\n== %s\n' "$*"; }
fail() { printf '\nFAIL: %s\n  logs: %s\n' "$*" "$out" >&2; exit 1; }

# ---------------------------------------------------------------------------
# 1. Build
# ---------------------------------------------------------------------------
if ((build)); then
    step "Building manifest-os and manifest"
    use=()
    if [[ -n $engine ]]; then
        echo "engine: $engine"
        use=(--config "patch.\"https://github.com/thanthal1/manifest\".manifest.path=\"$engine\"")
        # Building with it unpins the engine in Cargo.lock: put that back.
        cp "$repo/Cargo.lock" "$out/Cargo.lock"
        trap 'cp "$out/Cargo.lock" "$repo/Cargo.lock"' EXIT
    fi
    # What only goes to the VM is built the quick way, too.
    ((iso)) && how=(--release --features gui) || how=()
    (cd "$repo" && cargo build "${how[@]}" "${use[@]}" -p manifest-os -p manifest)
    if [[ -n $engine ]]; then
        cp "$out/Cargo.lock" "$repo/Cargo.lock"
        trap - EXIT
    fi
    if ((iso)); then
        step "Building the ISO"
        sudo QUICK_ISO=1 BUILT=1 "$repo/iso/build.sh" 2>&1 | tee "$out/iso-build.log"
    else
        cp "$repo"/target/debug/{manifest,manifest-os} "$out/http/" # run.sh takes them
        # Its version is the commit's that it was built from: the pinned one.
        rev=HEAD
        [[ -n $engine ]] || rev="$(sed -n 's|^source = "git+https://github.com/thanthal1/manifest?[^#]*#\(.*\)"|\1|p' "$repo/Cargo.lock" | head -n1)"
        for how in build build-deb build-rpm; do
            package="$(MANIFEST_REV="$rev" "${engine:-$repo/../manifest}/packaging/$how.sh" --binary "$out/http/manifest" "$out/http" 2>"$out/package.log")" ||
                fail "couldn't package the engine: $(tail -n3 "$out/package.log")"
            basename "$package" >>"$out/http/engine-packages"
        done
        # Bedrock as the next ISO would have it, if its patches changed.
        version="$(sed -n 's/^pub const VERSION: &str = "\(.*\)";/\1/p' "$repo/src/bedrock.rs")"
        sudo "$repo/iso/bedrock/build.sh" "$repo/iso/cache/bedrock-linux-$version-x86_64.sh" "$out/http/bedrock.sh" >"$out/bedrock-build.log" 2>&1 ||
            fail "couldn't build Bedrock: $(tail -n3 "$out/bedrock-build.log")"
    fi
fi
iso="$(ls -t "$repo"/iso/out/*.iso 2>/dev/null | head -n1 || true)"
[[ -f $iso ]] || fail "no ISO in iso/out/ (run without --no-build)"
echo "ISO: $iso"

# The install boot needs a kernel option (script=), so boot the ISO's own kernel
# and initramfs directly and point them at the ISO by its volume label.
bsdtar -xf "$iso" -C "$out" arch/boot/x86_64/vmlinuz-linux arch/boot/x86_64/initramfs-linux.img
label="$(dd if="$iso" bs=1 skip=32808 count=32 status=none | tr -d ' ')"
[[ -n $label ]] || fail "couldn't read the ISO's volume label"

# ---------------------------------------------------------------------------
# The VM
# ---------------------------------------------------------------------------
truncate -s 40G "$out/disk.raw"
fw=() share=()
if [[ $firmware == uefi ]]; then
    code=/usr/share/edk2/x64/OVMF_CODE.4m.fd
    vars=/usr/share/edk2/x64/OVMF_VARS.4m.fd
    [[ -f $code && -f $vars ]] || fail "UEFI firmware not found (install edk2-ovmf, or use --bios)"
    machine=()
    if ((secure)); then
        ovmf="$("$here/secure-boot.sh" get)" || fail "couldn't get firmware with Secure Boot"
        code="$ovmf/OVMF_CODE_4M.secboot.fd" vars="$out/factory-vars.fd"
        "$here/secure-boot.sh" off "$ovmf/OVMF_VARS_4M.ms.fd" "$vars"
        machine=(-machine "q35,smm=on" -global driver=cfi.pflash01,property=secure,value=on -global ICH9-LPC.disable_s3=1
                 -monitor "unix:$out/monitor.sock,server=on,wait=off")
    fi
    cp "$vars" "$out/vars.fd"
    fw=("${machine[@]}" -drive "if=pflash,format=raw,readonly=on,file=$code" -drive "if=pflash,format=raw,file=$out/vars.fd")
fi
# The simulated radios can't pass on what virtio's card receives: there's no room
# in it for the encryption.
((wifi)) && card=e1000e || card=virtio-net-pci
qemu=(qemu-system-x86_64 -enable-kvm -cpu host -m 4096 -smp 4 -display none
      -nic "user,model=$card" "${fw[@]}"
      -drive "file=$out/disk.raw,if=none,id=target,format=raw"
      -device virtio-blk-pci,drive=target,serial=manifest-target)
if [[ -n $cache ]]; then
    mkdir -p "$cache"
    share=(-virtfs "local,path=$cache,mount_tag=pkgcache,security_model=none")
fi

# The package lists that scripts/cache-packages.py fetched and the packages it
# fetched for them, as a mirror the install tries first: nothing has to be
# downloaded. Older lists name versions that mirrors no longer have.
if [[ -n $cache ]]; then
    for name in core extra multilib; do
        list="$(find "$repo/audit-results/pkg-cache-state" -name "$name.db" -mtime -3 -printf '%T@ %p\n' 2>/dev/null | sort -n | tail -n1 | cut -d' ' -f2- || true)" # there's no folder before the first run of it
        [[ -n $list ]] || continue
        mkdir -p "$out/http/mirror/$name/os/x86_64"
        cp "$list" "$out/http/mirror/$name/os/x86_64/$name.db"
        find "$cache" -maxdepth 1 -name '*.pkg.tar.*' ! -name '.*' ! -name '*.part' \
            -exec ln -s -t "$out/http/mirror/$name/os/x86_64" {} +
    done
    # What those lists don't have: from the AUR, or CachyOS, whose own builds
    # only its setups take.
    if [[ -d $out/http/mirror/core && -d $out/http/mirror/extra ]]; then
        python3 -I - "$cache" "$out/http/mirror" "$manifest" >"$out/http/unserved" <<'PY'
import pathlib, sys, tarfile
cache, mirror, manifest = map(pathlib.Path, sys.argv[1:])
served = set()
for db in mirror.glob("*/os/x86_64/*.db"):
    with tarfile.open(db) as t:
        for m in t:
            if m.name.endswith("/desc"):
                served.add(t.extractfile(m).read().decode().split("\n", 2)[1])
cachy = "cachy" in manifest.read_text()
# An older version of what they do have is no use to anyone.
bare = lambda file: file.rsplit("-", 3)[0]
theirs = {bare(name) for name in served}
for f in sorted(cache.glob("*.pkg.tar.*")):
    name = f.name.removesuffix(".sig")
    if not name.endswith(".part") and bare(name) not in theirs and (cachy or not name.endswith(("_v3.pkg.tar.zst", "_v4.pkg.tar.zst"))):
        print(f.name)
PY
    fi
fi

# The serial console: everything it prints goes to LOG, and SOCK types into it.
serial() { echo "-chardev socket,id=console,path=$2,server=on,wait=off,logfile=$1 -serial chardev:console"; }
# Type the disk's passphrase whenever the console asks for it.
unlocker() {
    [[ -n $passphrase ]] || return 0
    python3 -I - "$1" "$passphrase" <<'PY' &
import socket, sys, time
path, passphrase = sys.argv[1:]
for _ in range(100):
    try:
        s = socket.socket(socket.AF_UNIX); s.connect(path); break
    except OSError:
        time.sleep(0.1)
seen = b""
while data := s.recv(4096):
    seen = (seen + data)[-400:]
    # systemd's words, and those of Debian's initramfs-tools.
    if any(q in seen.lower() for q in (b"passphrase for", b"please unlock disk")):
        time.sleep(1); s.sendall(passphrase.encode() + b"\r"); seen = b""
PY
}

# Run the VM in the background and watch its serial log, so a boot that falls
# into a rescue shell or a kernel panic fails at once instead of waiting out
# the timeout. run_vm SECONDS LOG QEMU-ARGS...
run_vm() {
    local limit=$1 log=$2; shift 2
    : >"$log"
    # shellcheck disable=SC2046
    "${qemu[@]}" "$@" $(serial "$log" "$out/console.sock") &
    local vm=$! waited=0
    unlocker "$out/console.sock"
    while kill -0 "$vm" 2>/dev/null; do
        if grep -aqE 'Falling back to interactive prompt|Kernel panic|You are in emergency mode|Give root password for maintenance' "$log"; then
            sleep 2
            kill "$vm" 2>/dev/null
            wait "$vm" 2>/dev/null || true
            return 1
        fi
        if ((waited >= limit)); then
            kill "$vm" 2>/dev/null
            wait "$vm" 2>/dev/null || true
            echo "timed out after ${limit}s" >>"$log"
            return 1
        fi
        sleep 5
        ((waited += 5))
    done
    wait "$vm" 2>/dev/null || true
}

# Serve run.sh and the manifest to the VM. QEMU's user network reaches the
# host's loopback at 10.0.2.2.
[[ -n $cache ]] && echo "packages from earlier runs: $cache"
cp "$here/run.sh" "$out/http/run.sh"
((!profile)) || cp "$here/profile.py" "$out/http/profile.py"
port="$(python3 -I -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')"
python3 -I - "$here/manifest.json" "$manifest" "$out/http/manifest.json" "$port" "$base" "$out/http" <<'PY'
import json, pathlib, shlex, sys
base = sys.argv[5]
test, setup = (json.load(open(p)) for p in sys.argv[1:3])
if test != setup:
    boot = setup.setdefault("boot", {"loader": "grub"})
    boot["cmdline"] = boot.get("cmdline", []) + test["boot"]["cmdline"]
    for key in ("packages", "files"):
        have = setup.setdefault(key, [])
        have += [x for x in test[key] if x not in have]
    setup.setdefault("services", {}).setdefault("system", []).extend(test["services"]["system"])
# Alpine through serve.py, which keeps what it downloads.
strata = setup.setdefault("strata", [])
if not any(s["name"] == "alpine" for s in strata):
    strata += [dict(s) for s in test["strata"]]
for s in strata:
    if s["distro"] == "alpine":
        s.setdefault("mirror", f"http://10.0.2.2:{sys.argv[4]}/alpine")
# What a setup needs of Arch elsewhere comes through serve.py too.
if base != "arch" and test != setup and not any(s["name"] == "arch" for s in strata):
    strata.append({"name": "arch", "distro": "arch", "mirror": f"http://10.0.2.2:{sys.argv[4]}/arch"})
# The access point is in the VM, so the installed system has to run it too.
served = pathlib.Path(sys.argv[6])
if (served / "air.sh").exists():
    name, key = ((served / f"wifi-{what}").read_text().strip() for what in ("name", "key"))
    setup.setdefault("packages", []).append("iw")
    setup["files"] += [
        {"path": "/usr/local/bin/vm-air", "mode": "755", "content": (served / "air.sh").read_text()},
        {"path": "/etc/vm-air", "mode": "600", "content": f"NAME={shlex.quote(name)}\nKEY={key}\n"},
        {"path": "/etc/systemd/system/vm-air.service", "content": "[Unit]\nDescription=The test VM's access point\n"
         "Before=network-pre.target NetworkManager.service\nWants=network-pre.target\n\n[Service]\nType=oneshot\nRemainAfterExit=yes\n"
         "ExecStart=/bin/sh -c '. /etc/vm-air; exec /usr/local/bin/vm-air up \"$$NAME\" \"$$KEY\"'\n\n[Install]\nWantedBy=multi-user.target\n"},
    ]
    setup["services"]["system"].append("vm-air.service")
json.dump(setup, open(sys.argv[3], "w"), indent=2)
PY
# The base is the plan's to say, as the installer does: the engine then puts the
# setup's packages in its words. By the shorter route to them.
[[ $base == arch ]] || echo '"base": {"distro": "'"$base"'", "mirror": "http://10.0.2.2:'"$port/$base"'"},' >"$out/http/base"
# For run.sh: refused only once its answer, a desktop there isn't, is filled in.
echo '{"schema_version":"1.0.0","survey":[{"id":"wm","type":"text","label":"Desktop","required":true}],"desktop":"{{wm}}"}' >"$out/http/refused.json"
# And one whose only fault is a package that doesn't exist, which takes the
# package lists and the AUR to find out.
echo '{"schema_version":"1.0.0","base":"'"$base"'","packages":["htop","manifest-no-such-package"]}' >"$out/http/typo.json"
python3 -I "$here/serve.py" "$port" "$out/http" "$repo/audit-results" >"$out/http.log" 2>&1 &
server=$!
cleanup() {
    kill "$server" 2>/dev/null || true
    pkill -f -- "file=$out/disk.raw" 2>/dev/null || true
    ((keep)) || rm -f "$out/disk.raw"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# ---------------------------------------------------------------------------
# 2. Install
# ---------------------------------------------------------------------------
step "Installing in the VM ($firmware); serial log: $out/install.log"
# The ISO goes in as a read-only virtio disk, not an emulated CD: the live
# initramfs didn't find an IDE CD-ROM here. run.sh finds the target disk by its
# serial number, so the disks' order doesn't matter.
run_vm 5400 "$out/install.log" -no-reboot "${share[@]}" \
    -drive "file=$iso,if=virtio,format=raw,readonly=on" \
    -kernel "$out/arch/boot/x86_64/vmlinuz-linux" \
    -initrd "$out/arch/boot/x86_64/initramfs-linux.img" \
    -append "archisobasedir=arch archisolabel=$label script=http://10.0.2.2:$port/run.sh console=tty0 console=ttyS0,115200" || true
[[ -s $out/install.log ]] || fail "QEMU didn't start (its error is above)"
grep -q '^INSTALL_EXIT=0' "$out/install.log" ||
    fail "the install didn't succeed: $(grep -a '^INSTALL_EXIT=' "$out/install.log" || tail -n 3 "$out/install.log" | tr -d '\r')"
# The progress events a front-end would read (docs/front-ends.md): all six
# stages, in order, then `finished` and nothing after it.
# The console's login prompt can be on the line that one of ours starts on.
log="$(tr -d '\r' < "$out/install.log" | sed 's/^[^ ]* login: \([A-Z_]*[ =]\)/\1/')"
events="$(sed -n 's/^EVENT //p' <<<"$log")"
printf '%s\n' "$events" > "$out/events.jsonl"
stages="$(grep -o '"event":"stage","index":[0-9]*' <<<"$events" | grep -o '[0-9]*$' | paste -sd' ')"
[[ $stages == "1 2 3 4 5 6" ]] || fail "the events didn't report the six stages in order (got: ${stages:-none})"
[[ "$(tail -n1 <<<"$events")" == '{"event":"finished","reboot":false,"at":'* ]] ||
    fail "the events didn't end with finished: $(tail -n1 <<<"$events")"
! grep -q test1234 <<<"$events" || fail "the events contain the account password"
[[ -z $passphrase ]] || ! grep -aqF "$passphrase" "$out/install.log" || fail "the install log contains the disk's passphrase"
for bad in missing.json refused.json typo.json; do
    grep -q "^REFUSED $bad refused=yes disk-untouched=yes:" <<<"$log" ||
        fail "a manifest that can't be installed wasn't refused before the disk: $(grep "^REFUSED $bad" <<<"$log" || echo "no report for $bad")"
done
grep -q '^PASSWORD_LEFT=$' <<<"$log" || fail "the account's password is on the disk: $(grep '^PASSWORD_LEFT=' <<<"$log")"
if ((wifi)); then
    grep -q '^WIFI joined; ways out: wlan[0-9]* *$' <<<"$log" || fail "the live system isn't on Wi-Fi alone: $(grep '^WIFI ' <<<"$log" || echo "no report")"
    grep -Eq '^WIFI_LEFT=/mnt/etc/NetworkManager/system-connections/[^ ]* *$' <<<"$log" ||
        fail "the Wi-Fi password isn't in one place on the disk: $(grep '^WIFI_LEFT=' <<<"$log")"
    ! grep -aq 'horse battery' "$out/install.log" || fail "the install log contains the Wi-Fi password"
fi
grep -q '^STAGE_LEFT=$' <<<"$log" || fail "the staged manifest was left behind: $(grep '^STAGE_LEFT=' <<<"$log")"
[[ $firmware != uefi ]] || grep -Eq 'made boot entry [0-9A-F]{4} the UEFI default' <<<"$log" ||
    fail "the computer has no boot entry that starts the new system"
! grep -q '"event":"warning"' <<<"$events" || fail "the install warned: $(grep -m1 '"event":"warning"' <<<"$events")"
if [[ -n $beside ]]; then
    grep -q '^NEIGHBOUR unharmed=yes$' <<<"$log" || fail "the other system was harmed: $(grep '^NEIGHBOUR unharmed' <<<"$log" || echo "no report")"
    echo "the $beside beside it: unharmed"
fi
echo "install: ok (events: 6 stages, then finished; bad manifests refused first; no password left)"
# How long each stage took, from the events' timestamps.
python3 -I -c '
import json, sys
ev = [json.loads(l) for l in sys.stdin if l.strip()]
marks = [(e["title"], e["at"]) for e in ev if e["event"] == "stage"]
end = ev[-1]["at"]
for i, (title, at) in enumerate(marks):
    nxt = marks[i + 1][1] if i + 1 < len(marks) else end
    print(f"  {nxt - at:7.0f} s  {title}")
print(f"  {end - ev[0]["at"]:7.0f} s  in all")
' <<<"$events" | tee "$out/timing.txt"
if ((profile)); then
    sed -n 's/^PROFILE //p' <<<"$log" >"$out/profile.jsonl"
    python3 -I "$here/profile.py" "$out/profile.jsonl" | tee "$out/profile.txt"
fi

# ---------------------------------------------------------------------------
# 3. First boot
# ---------------------------------------------------------------------------
step "Booting the installed system; serial log: $out/boot.log"
# Reboots are allowed here: Bedrock may reboot while it finishes converting.
# The check the test manifest installed powers the VM off when it's done.
if ((secure)); then
    code="$(sed -n 's/.*"event":"secure_boot","code":"\([0-9]*\)".*/\1/p' <<<"$events")"
    [[ $code =~ ^[0-9]{8}$ ]] || fail "the installer gave no code for the blue screen"
    "$here/secure-boot.sh" on "$out/vars.fd" "$out/vars.fd"
    : >"$out/boot.log"
    "$here/secure-boot.sh" approve "$out/monitor.sock" "$out/boot.log" "$code" &
fi
run_vm 1800 "$out/boot.log" || true

# ---------------------------------------------------------------------------
# 4. The first boot's checks
# ---------------------------------------------------------------------------
# A quiet boot can leave a terminal code on the line the report starts on.
report="$(tr -d '\r' < "$out/boot.log" | sed -n '/MANIFEST_VM_CHECK_BEGIN/,/^MANIFEST_VM_CHECK_END/p' | sed '1s/.*MANIFEST/MANIFEST/; s/^[^ ]* login: check /check /')"
[[ -n $report ]] || fail "the installed system never reported (it didn't boot, or hung: see boot.log)"
echo "$report" | tee "$out/report.txt"
problems=()
grep -q '^check bedrock=yes' <<<"$report" || problems+=("not Bedrock")
grep -q '^check hijack-finished=yes' <<<"$report" || problems+=("Bedrock's first-boot conversion didn't finish")
grep -Eq "^check strata=.*\\b$base\\b" <<<"$report" || problems+=("no $base stratum")
case "$base" in debian | ubuntu) its=/etc/apt ;; fedora) its=/etc/yum.repos.d ;; opensuse) its=/etc/zypp ;; *) its=/etc/pacman.d ;; esac
grep -q "^check base=$its \$" <<<"$report" || problems+=("something of another distro is on it")
grep -q '^check from-alpine=1 alpine 0 inactive$' <<<"$report" || problems+=("the package from Alpine didn't arrive")
grep -Eq '^check from-arch=(none|[1-9][0-9]* of [0-9]+ yes)$' <<<"$report" || problems+=("a package from Arch didn't arrive, or programs can't see its fonts")
! grep -q '^check keyring=.*:asks' <<<"$report" || problems+=("a keyring is not opened at login, so saving a password there asks for one or fails")
grep -q '^check user=yes' <<<"$report" || problems+=("the account is missing")
grep -q '^check hostname=vmtest$' <<<"$report" || problems+=("the hostname wasn't applied")
grep -q '^check full-name=Test User$' <<<"$report" || problems+=("the account's full name wasn't applied")
grep -q '^check root-account=L' <<<"$report" || problems+=("root isn't locked")
grep -q '^check timezone=.*Europe/Dublin$' <<<"$report" || problems+=("the time zone wasn't applied")
grep -q '^check timezone-name=Europe/Dublin$' <<<"$report" || problems+=("systemd doesn't know which time zone it is")
grep -q '^check boot-menu-wait=0$' <<<"$report" || problems+=("Bedrock's settings weren't applied")
grep -aq 'Init number: (' "$out/boot.log" && problems+=("the first boot waited at Bedrock's menu")
# The base manifest asks for them, and only btrfs can have them.
points="5 of 5"; [[ $filesystem == btrfs ]] || points=" of 0\\?"
grep -q "^check restore-points=$points$" <<<"$report" || problems+=("the restore points aren't what the manifest says, or there should be none")
grep -q '^check by-hand= *$' <<<"$report" || problems+=("a new system says it was changed by hand")
# The app is only packaged for Arch yet.
[[ $base == arch ]] && app=yes || app=no
grep -Eq "^check desktop=(yes snapshots-app=$app|no snapshots-app=no)$" <<<"$report" || problems+=("System Snapshots goes with a desktop, and only with one")
grep -q '^check engine=manifest 0$' <<<"$report" || problems+=("the engine isn't pacman's alone, so updates won't reach it")
grep -q '^check online=yes$' <<<"$report" || problems+=("the installed system isn't online")
grep -q '^check follow=enabled Up to date with ' <<<"$report" || problems+=("the installed system doesn't follow where the plan said its setup is from")
grep -q '^check history=yes$' <<<"$report" || problems+=("the applied manifest wasn't recorded, so there's no rollback")
grep -q '^check os-name=Manifest OS$' <<<"$report" || problems+=("os-release doesn't say Manifest OS")
grep -q '^check fastfetch=OS: Manifest OS' <<<"$report" || problems+=("fastfetch doesn't say Manifest OS")
grep -Eq '^check keyboard=gb (KEYMAP=uk|console="gb")$' <<<"$report" || problems+=("the keyboard layout wasn't applied")
grep -q '^check not-theirs=0$' <<<"$report" || problems+=("files in the account's home belong to someone else")
grep -q '^check homes=tester $' <<<"$report" || problems+=("/home has someone else's folder")
grep -Eq '^check login-screen=(none|ok .*)$' <<<"$report" || problems+=("the login screen isn't installed")
if ((wifi)); then
    grep -qxF "check wifi=wifi:connected:$ssid " <<<"$report" || problems+=("the installed system didn't join the Wi-Fi by itself")
    grep -Eq '^check ways-out=wlan[0-9]+ $' <<<"$report" || problems+=("the installed system has another way out than Wi-Fi")
    grep -q '^check wifi-file=600 root $' <<<"$report" || problems+=("others can read the Wi-Fi password")
    grep -qF "\"ssid\":\"${ssid// /}\"" <<<"$(grep '^check wifi-recorded=' <<<"$report")" || problems+=("the Wi-Fi network isn't in the recorded manifest")
    grep -q '^check wifi-in-history=0$' <<<"$report" || problems+=("the Wi-Fi password is in the recorded manifests")
fi
if [[ $beside == linux ]]; then
    grep -q '^check boot-menu=.*Neighbour Linux 1' <<<"$report" || problems+=("the other Linux isn't in the boot menu")
fi
if [[ $beside == windows ]]; then
    [[ $(grep '^check boot-menu=' <<<"$report" | grep -o 'Windows Boot Manager' | wc -l) == 1 ]] || problems+=("Windows isn't in the boot menu once")
    grep -q '^check hardware-clock=LOCAL$' <<<"$report" || problems+=("the clock doesn't keep local time beside Windows")
else
    ! grep -q '^check hardware-clock=LOCAL$' <<<"$report" || problems+=("the clock keeps local time without Windows")
fi
if grep -q '^check desktop=yes' <<<"$report"; then
    grep -q '^check printing=enabled enabled 1 scheduler is running$' <<<"$report" || problems+=("printing isn't set up")
else
    ! grep -q '^check printing=enabled' <<<"$report" || problems+=("printing is set up without a desktop")
fi
if ((secure)); then
    grep -q '^check secure-boot=1 trusted$' <<<"$report" || problems+=("it didn't start with Secure Boot on, or its key isn't trusted")
    ! grep -aq 'prohibited by secure boot policy' "$out/boot.log" || problems+=("GRUB wants something that isn't in its signed copy")
fi
# The disk's layout.
grep -q "^check root=$filesystem on " <<<"$report" || problems+=("root isn't $filesystem")
[[ -n $passphrase ]] && encrypted=true || encrypted=false
grep -q "^check disk=.*\"filesystem\":\"$filesystem\"" <<<"$report" && grep -q "^check disk=.*\"encrypted\":$encrypted,.*\"swap_gb\":" <<<"$report" ||
    problems+=("the manifest doesn't say what the disk is")
# openSUSE's login.defs is in /usr/etc, and /etc/environment does it there.
grep -Eq '^check login-path=1 (2|none)$' <<<"$report" || problems+=("logging in doesn't give Bedrock's PATH")
swap="$(sed -n 's/^check swap=//p' <<<"$report")"
[[ $swap == *zram0* ]] || problems+=("no compressed swap")
[[ -z $(stored swap_gb) ]] || (($(wc -w <<<"$swap") >= 2)) || problems+=("the swap partition isn't in use")
if [[ -n $(stored root_gb) ]]; then
    grep -q "^check separate-home=$filesystem$" <<<"$report" || problems+=("/home isn't its own filesystem")
fi
if [[ -n $passphrase ]]; then
    grep -Eq '^check root=.* on lvm crypt part disk $' <<<"$report" || problems+=("root isn't on the encrypted disk")
    ! grep '^check initramfs=' <<<"$report" | grep -Eqv '(KEYMAP=uk|keymap) asks-for-passphrase$' || problems+=("an initramfs asks for the passphrase with the wrong keymap")
    grep -q '^check initramfs=' <<<"$report" || problems+=("no initramfs was checked")
fi
if ((${#problems[@]})); then
    fail "$(IFS=';'; echo "${problems[*]}")"
fi
# ---------------------------------------------------------------------------
# 5. The same disk in another computer
# ---------------------------------------------------------------------------
if [[ $firmware == uefi ]]; then
    step "Booting it with blank firmware settings; serial log: $out/fallback.log"
    cp "$vars" "$out/blank-vars.fd"
    : >"$out/fallback.log"
    # -snapshot: nothing this boot writes is kept, so it can be cut off.
    # shellcheck disable=SC2046
    "${qemu[@]/"$out/vars.fd"/"$out/blank-vars.fd"}" -snapshot $(serial "$out/fallback.log" "$out/console.sock") &
    vm=$! up=0
    unlocker "$out/console.sock"
    for _ in $(seq 90); do
        # Windows's EFI partition comes first on a shared disk, so its loader
        # is the one a computer without boot entries finds.
        grep -aq 'Bedrock Linux' "$out/fallback.log" && { up=1; break; }
        [[ $beside == windows ]] && grep -aq WINDOWS-STANDIN-STARTED "$out/fallback.log" && { up=1; break; }
        kill -0 "$vm" 2>/dev/null || break
        sleep 1
    done
    kill "$vm" 2>/dev/null || true
    wait "$vm" 2>/dev/null || true
    rm -f "$out/blank-vars.fd"
    ((up)) || fail "it doesn't boot without its firmware entry: no working fallback loader (see fallback.log)"
    echo "check fallback-boot=yes"
fi

# ---------------------------------------------------------------------------
# 6. The other system
# ---------------------------------------------------------------------------
if [[ $beside == windows ]]; then
    step "Starting Windows's stand-in from the boot menu; serial log: $out/windows.log"
    # Choose it for one start, as grub-reboot does, in GRUB's own settings.
    esp="$(sfdisk --json "$out/disk.raw" | python3 -I -c '
import json, sys
t = json.load(sys.stdin)["partitiontable"]
print([p["start"] for p in t["partitions"] if p["type"].startswith("C12A7328")][-1] * t["sectorsize"])')"
    export MTOOLS_SKIP_CHECK=1
    mcopy -n -i "$out/disk.raw@@$esp" ::/grub/grub.cfg "$out/grub.cfg"
    entry="$(sed -n "s/^menuentry '\(Windows[^']*\)'.*/\1/p" "$out/grub.cfg" | head -n1)"
    grub-editenv "$out/grubenv" create
    grub-editenv "$out/grubenv" set "next_entry=$entry"
    mcopy -o -i "$out/disk.raw@@$esp" "$out/grubenv" ::/grub/grubenv
    started=WINDOWS-STANDIN-STARTED
    if ((secure)); then
        # The stand-in isn't signed by Microsoft, as Windows is. Shim is, so it
        # stands in, and says so when it finds nothing to start there.
        first="$(sfdisk --json "$out/disk.raw" | python3 -I -c '
import json, sys
t = json.load(sys.stdin)["partitiontable"]
print([p["start"] for p in t["partitions"] if p["type"].startswith("C12A7328")][0] * t["sectorsize"])')"
        mcopy -n -i "$out/disk.raw@@$esp" ::/EFI/ManifestOS/shimx64.efi "$out/signed-by-microsoft.efi"
        mcopy -o -i "$out/disk.raw@@$first" "$out/signed-by-microsoft.efi" ::/EFI/Microsoft/Boot/bootmgfw.efi
        started='Failed to open .*EFI.Microsoft.Boot'
    fi
    run_vm 60 "$out/windows.log" -snapshot || true
    grep -aqi "$started" "$out/windows.log" || fail "Windows doesn't start from the boot menu (see windows.log)"
    echo "check windows-starts=yes"
fi

printf '\nPASS (%s): installed, booted, and came up as Bedrock Linux.\n  logs: %s\n' "$firmware" "$out"
