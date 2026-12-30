#!/bin/sh
# Give a test VM Wi-Fi and nothing else (scripts/vm-test.sh --wifi). Runs in the
# live system and, as a service, in the installed one.
#
#   air.sh up NAME KEY    put the VM's wired card behind an access point called NAME
#   air.sh report         what the installed system made of it, for vm-test.sh
#
# The kernel's simulated radios (mac80211_hwsim): the system keeps one. The other
# goes, with the wired card, into a network of its own, where it's the access
# point and bridges to the wire. KEY is the network's key, not its password, which
# is to be found nowhere but where the installer puts it.
set -eu

up() {
    modprobe mac80211_hwsim radios=2
    udevadm settle -t 10
    wired= phy=
    for dev in /sys/class/net/*; do
        [ -e "$dev/device" ] && [ ! -e "$dev/phy80211" ] && wired="${dev##*/}"
    done
    for dev in /sys/class/ieee80211/*; do phy="${dev##*/}"; done
    ap="$(ls "/sys/class/ieee80211/$phy/device/net" | head -n1)"
    echo "air: $wired is behind $ap ($phy)"

    ip netns add air
    ip link set "$wired" netns air
    iw phy "$phy" set netns name air
    in_air() { ip netns exec air "$@"; }
    in_air ip link add br0 type bridge forward_delay 0
    in_air ip link set "$wired" master br0
    in_air ip link set "$wired" up
    in_air ip link set br0 up

    umask 077
    cat >/run/air.conf <<S
# Without looking around first, which takes over five seconds.
ap_scan=2
network={
ssid=$(printf %s "$1" | od -An -tx1 | tr -d ' \n')
mode=2
frequency=2412
key_mgmt=WPA-PSK
proto=RSN
pairwise=CCMP
group=CCMP
psk=$2
}
S
    in_air wpa_supplicant -B -i "$ap" -b br0 -c /run/air.conf -f /run/air.log
    for _ in $(seq 200); do grep -q AP-ENABLED /run/air.log && break; sleep 0.1; done
    grep -q AP-ENABLED /run/air.log || { cat /run/air.log; exit 1; }
    in_air ip link set "$ap" master br0
}

report() {
    export LC_ALL=C.UTF-8
    echo "check wifi=$(nmcli -t -f TYPE,STATE,CONNECTION device | grep '^wifi:' | tr '\n' ' ')"
    echo "check ways-out=$(ip -o route show default | sed 's/.* dev \([^ ]*\).*/\1/' | sort -u | tr '\n' ' ')"
    echo "check wifi-file=$(find /etc/NetworkManager/system-connections -type f -printf '%m %u ')"
    # In what's recorded, only that there is one.
    echo "check wifi-recorded=$(manifest current | tr -d ' \n' | grep -o '"wifi":\[[^]]*\]')"
    # Not spelled out: this script is in the manifest, and so in the history.
    echo "check wifi-in-history=$(git -c safe.directory='*' -C /var/lib/manifest-os/history log -p --all | grep -c 'horse[ ]battery')"
}

"$@"
