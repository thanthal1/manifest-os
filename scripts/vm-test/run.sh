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

# Programs newer than the ISO's, from vm-test.sh --no-iso.
for name in manifest manifest-os; do
    if curl -fsS --retry 5 --retry-connrefused "$base/$name" -o "/tmp/$name" 2>/dev/null; then
        install -m755 "/tmp/$name" "/usr/local/bin/$name" && echo "using a newer $name than the ISO's"
    fi
done

if curl -fsS "$base/bedrock.sh" -o /tmp/bedrock.sh 2>/dev/null; then
    install -m755 /tmp/bedrock.sh /usr/share/manifest-os/bedrock/bedrock-linux-x86_64.sh && echo "using a newer Bedrock than the ISO's"
fi

if packages="$(curl -fsS "$base/engine-packages" 2>/dev/null)"; then
    rm -rf /usr/share/manifest-os/engine
    for package in $packages; do
        curl -fsS --create-dirs -o "/usr/share/manifest-os/engine/$package" "$base/$package"
    done
fi

# With --wifi, that's the only way out from here on.
if curl -fsS "$base/air.sh" -o /tmp/air.sh 2>/dev/null; then
    for what in name key password; do curl -fsS "$base/wifi-$what" -o "/run/wifi-$what"; done
    # It would take both radios for itself.
    systemctl stop iwd
    bash /tmp/air.sh up "$(cat /run/wifi-name)" "$(cat /run/wifi-key)"
    systemctl start iwd
    for _ in $(seq 10); do
        said="$(manifest-os wifi connect "$(cat /run/wifi-name)" --passphrase-stdin 2>&1 </run/wifi-password)" && break
        sleep 1
    done
    echo "$said"
    for _ in $(seq 30); do curl -fsS -m 2 -o /dev/null "$base/manifest.json" && break; sleep 1; done
    echo "WIFI $(iwctl station list | grep -q ' connected' && echo joined || echo not joined); ways out: $(ip -o route show default | sed 's/.* dev \([^ ]*\).*/\1/' | sort -u | tr '\n' ' ')"
    rm -f /run/wifi-password
fi

# Packages kept from earlier tests, unless vm-test.sh ran with --fresh. The
# installer copies what's in the live system's cache into the new system's.
# What vm-test.sh's mirror serves needn't be there, and copying it all takes
# over a minute.
kept=/run/pkgcache cache=/var/cache/pacman/pkg
modprobe 9pnet_virtio 2>/dev/null || true
mkdir -p "$kept"
if mount -t 9p -o trans=virtio,version=9p2000.L,msize=512000 pkgcache "$kept" 2>/dev/null; then
    cp -n "$cache"/*.pkg.tar.* "$kept/" 2>/dev/null || true
    curl -fsS "$base/unserved" -o /tmp/unserved || (cd "$kept" && ls | grep '\.pkg\.tar\.') >/tmp/unserved
    while read -r name; do ln -s "$kept/$name" "$cache/" 2>/dev/null || true; done </tmp/unserved
    echo "using $(ls "$kept"/*.zst | wc -l) packages from earlier runs, $(wc -l </tmp/unserved) of them not on the mirror"
fi

# Keep what the install downloads for the next one, as it arrives: an install
# that fails or runs out of time has still paid for its packages. pacman gives
# a file its real name only once it's whole, and so does this.
keep_packages() {
    local f name
    for f in /mnt/var/cache/pacman/pkg/*.pkg.tar.*; do
        name="${f##*/}"
        [[ -f $f && $name != *.part && ! -e $kept/$name ]] || continue
        cp "$f" "$kept/.$name.tmp" 2>/dev/null && mv "$kept/.$name.tmp" "$kept/$name"
    done
}

# The target disk is the one scripts/vm-test.sh gave the serial manifest-target.
disk="$(readlink -f /dev/disk/by-id/virtio-manifest-target 2>/dev/null || true)"
# With --beside, another system is on it already.
alongside=
if beside="$(curl -fsS "$base/beside" 2>/dev/null)" && [[ -b $disk ]]; then
    curl -fsS "$base/neighbour.sh" -o /tmp/neighbour.sh
    bash /tmp/neighbour.sh make "$beside" "$disk"
    alongside="\"alongside\": {\"shrink\": \"$disk$(cat /run/neighbour/big)\", \"gb\": 26},"
fi
# The package lists that go with the kept packages, served by vm-test.sh.
mirror=
if curl -fsSI "$base/mirror/core/os/x86_64/core.db" >/dev/null 2>&1; then
    mirror="\"mirror\": \"$base/mirror/\$repo/os/\$arch\","
fi
secure="$(curl -fsS "$base/secure-boot" 2>/dev/null)" || secure=
distro="$(curl -fsS "$base/base" 2>/dev/null)" || distro=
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
{"disk": "$disk", $alongside $secure $mirror $distro "storage": $storage, "manifest": "/root/vm-test.json",
 "account": {"username": "tester", "password": "test1234", "full_name": "Test User"}, "hostname": "vmtest",
 "follow": {"source": "https://github.com/thanthal1/manifest", "path": "examples/sway-pro.json", "every": "week"},
 "answers": {"system.timezone": "Europe/Dublin", "system.keyboard": "gb"}}
EOF
    # A manifest that can't be installed must be refused with the disk still
    # untouched: one that isn't there, one that's only wrong once the answers
    # are filled in, and one that names a package that doesn't exist.
    for bad in missing.json refused.json typo.json; do
        printf '{"disk": "%s", "manifest": "%s", %s "answers": {"wm": "swya"}}' "$disk" "$base/$bad" "$mirror" > /root/bad.json
        said="$(manifest-os provision --plan /root/bad.json --no-reboot 2>&1)" && refused=no || refused=yes
        if [[ -n $alongside ]]; then
            bash /tmp/neighbour.sh check "$disk" 2>&1 | grep -q 'unharmed=yes' && blank=yes || blank=no
        else
            [[ -z "$(blkid -p "$disk")" ]] && blank=yes || blank=no
        fi
        echo "REFUSED $bad refused=$refused disk-untouched=$blank: $(tail -n1 <<<"$said")"
    done
    keeper=
    if mountpoint -q "$kept"; then
        while sleep 20; do keep_packages; done &
        keeper=$!
    fi
    # Each log line gets the seconds since the install began, so a slow
    # spot in the log shows itself.
    start=$SECONDS
    profiler=
    if curl -fsS "$base/profile.py" -o /tmp/profile.py 2>/dev/null; then
        python3 -I /tmp/profile.py record >/tmp/profile.jsonl &
        profiler=$!
    fi
    manifest-os provision --plan /root/plan.json --events /root/events.jsonl --no-reboot 2>&1 |
        while IFS= read -r line; do printf '[+%5d s] %s\n' "$((SECONDS - start))" "$line"; done
    rc=${PIPESTATUS[0]}
    if [[ -n $profiler ]]; then
        kill "$profiler"
        wait "$profiler" 2>/dev/null
        sed 's/^/PROFILE /' /tmp/profile.jsonl
    fi
    if [[ -n $keeper ]]; then
        kill "$keeper" 2>/dev/null
        wait "$keeper" 2>/dev/null
        keep_packages
    fi
    rm -f /root/plan.json
    sed 's/^/EVENT /' /root/events.jsonl
else
    echo "couldn't fetch $base/manifest.json"
fi
# The account's password must be nowhere on the new disk but, hashed, in shadow.
echo "PASSWORD_LEFT=$(grep -rlsF --exclude-dir=pkg --exclude-dir=archives test1234 /mnt/{etc,var,root,home,boot,tmp} | tr '\n' ' ')"
[[ ! -e /run/wifi-name ]] || echo "WIFI_LEFT=$(grep -rlsF --exclude-dir=pkg --exclude-dir=archives 'horse battery' /mnt/{etc,var,root,home,boot,tmp} | tr '\n' ' ')"
echo "STAGE_LEFT=$(ls -d /run/manifest-os-stage /mnt/etc/manifest-install.json /mnt/etc/manifest-answers.json 2>/dev/null | tr '\n' ' ')"
echo "INSTALL_EXIT=$rc"
sync
umount -R /mnt 2>/dev/null || true
[[ -z $alongside ]] || bash /tmp/neighbour.sh check "$disk"
poweroff
