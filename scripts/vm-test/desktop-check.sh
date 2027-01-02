#!/bin/bash
# Try the everyday things people expect of a desktop, from inside a logged-in
# session, and print one `PASS name` or `FAIL name: why` line each. Run by
# scripts/desktop-test.py; it also works by hand in any graphical session.
# Takes well under a minute.

pass() { echo "PASS $1"; }
fail() { echo "FAIL $1: ${*:2}"; }
have() { command -v "$1" >/dev/null 2>&1; }
# check NAME WHY-IT-FAILED COMMAND...
check() {
    local name="$1" why="$2"; shift 2
    if timeout 15 "$@" >/dev/null 2>&1; then pass "$name"; else fail "$name" "$why"; fi
}
portal() { timeout 20 busctl --user call org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop "$@" 2>&1; }
portal_has() { timeout 20 busctl --user get-property org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop "org.freedesktop.portal.$1" version 2>&1; }

echo "INFO desktop=$XDG_CURRENT_DESKTOP session=$XDG_SESSION_TYPE user=$USER"

# --- What the screenshot key, pressed before this ran, left behind
shot="$(find "$(xdg-user-dir PICTURES)" -name '*.png' -newer /run/systemd/seats 2>/dev/null | head -n1)"
[ -s "$shot" ] && pass "screenshot-key ($shot)" || fail screenshot-key "nothing in $(xdg-user-dir PICTURES)"
timeout 5 wl-paste --list-types 2>/dev/null | grep -q image/png && pass screenshot-is-copied || fail screenshot-is-copied "$(timeout 5 wl-paste --list-types 2>&1 | head -n1)"

# --- What the test typed in the terminal first: scripts/desktop-test.py
if [ -e /tmp/typed ]; then
    grep -q /run/media/ /tmp/automounted 2>/dev/null && pass usb-stick-mounts || fail usb-stick-mounts "had to be mounted by hand"
    case "$(cat /tmp/typed)" in
        xx) pass keyboard-layout ;;
        *@@*) fail keyboard-layout "the desktop has a US layout, the installer was told gb" ;;
        *) fail keyboard-layout "typed $(cat /tmp/typed)" ;;
    esac
fi

# --- Clipboard
text="copied-$RANDOM"
printf %s "$text" | wl-copy --foreground & copier=$!
sleep 1
[ "$(timeout 5 wl-paste -n)" = "$text" ] && pass copy-paste || fail copy-paste "pasted something else"
kill $copier 2>/dev/null; wait $copier 2>/dev/null; sleep 1
[ "$(timeout 5 wl-paste -n 2>/dev/null)" = "$text" ] && pass clipboard-survives-closing || fail clipboard-survives-closing "gone once the window closed"
if pgrep -x noctalia >/dev/null; then
    timeout 5 noctalia msg clipboard-text 2>&1 | grep -q "$text" && pass clipboard-history || fail clipboard-history "noctalia didn't keep it"
elif pgrep -x qs >/dev/null; then
    # AQUA's shell keeps the history in memory, fed by this.
    pgrep -f 'wl-paste --type text --watch' >/dev/null && pass clipboard-history || fail clipboard-history "AQUA isn't watching the clipboard"
elif [ "$XDG_CURRENT_DESKTOP" = KDE ]; then
    busctl --user call org.kde.klipper /klipper org.kde.klipper.klipper getClipboardHistoryMenu 2>&1 | grep -q "$text" && pass clipboard-history || fail clipboard-history "klipper didn't keep it"
else
    cliphist list 2>/dev/null | grep -q "$text" && pass clipboard-history || fail clipboard-history "cliphist didn't keep it"
fi

# --- Portals: file pickers, screen sharing, dark mode
portal_has FileChooser | grep -q '^u' && pass file-picker || fail file-picker "$(portal_has FileChooser)"
portal_has ScreenCast | grep -q '^u' && pass screen-sharing || fail screen-sharing "$(portal_has ScreenCast)"
dark="$(portal org.freedesktop.portal.Settings ReadOne ss org.freedesktop.appearance color-scheme)"
[ "$dark" = "v u 1" ] && pass dark-mode || fail dark-mode "portal says: $dark"

# --- Session services
owner() { busctl --user status "$1" >/dev/null 2>&1; }
have notify-send && timeout 5 notify-send "Desktop check" "Notifications work" && pass notifications || fail notifications "nothing shows them"
# With an agent, polkit asks and waits for an answer; without one it says no at once.
timeout 4 pkcheck --action-id org.freedesktop.policykit.exec --process $$ --allow-user-interaction >/dev/null 2>&1
[ $? = 124 ] && pass password-prompts || fail password-prompts "nothing asks for the password"
if have secret-tool; then
    printf hush | timeout 10 secret-tool store --label=check manifest check 2>/dev/null \
        && [ "$(timeout 10 secret-tool lookup manifest check 2>/dev/null)" = hush ] && pass saved-passwords || fail saved-passwords "the keyring is locked or missing"
    timeout 5 secret-tool clear manifest check 2>/dev/null
else fail saved-passwords "no secret-tool"; fi
# As a KDE app does, in one connection: the wallet closes when the app is gone.
if have kwalletd6 && python3 -c 'from gi.repository import Gio' 2>/dev/null; then
    said="$(timeout 20 python3 - 2>&1 <<'PY'
from gi.repository import Gio, GLib
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
def call(method, kinds, *values):
    return bus.call_sync("org.kde.kwalletd6", "/modules/kwalletd6", "org.kde.KWallet", method,
                         GLib.Variant(kinds, values) if kinds else None, None, 0, 15000, None).unpack()[0]
wallet = call("open", "(sxs)", call("networkWallet", None), 0, "check")
call("writePassword", "(issss)", wallet, "Passwords", "manifest-check", "hush", "check")
print(call("readPassword", "(isss)", wallet, "Passwords", "manifest-check", "check"))
call("removeEntry", "(isss)", wallet, "Passwords", "manifest-check", "check")
PY
)"
    [ "$said" = hush ] && pass saved-passwords-of-kde-apps || fail saved-passwords-of-kde-apps "$(tail -n1 <<<"$said")"
fi
for dir in DOWNLOAD DOCUMENTS PICTURES; do
    d="$(xdg-user-dir $dir)"; [ "$d" != "$HOME" ] && [ -d "$d" ] && pass "folder-$dir" || fail "folder-$dir" "$d"
done

# --- Sound, network, time, Bluetooth, power
timeout 10 wpctl status 2>/dev/null | grep -q '\* *[0-9]*\. ' && pass sound || fail sound "no default output: $(timeout 5 wpctl status 2>&1 | grep -A3 Sinks | tr '\n' ' ')"
check volume "wpctl can't change it" wpctl set-volume @DEFAULT_AUDIO_SINK@ 40%
[ "$(nmcli -t -f STATE general 2>/dev/null)" = connected ] && pass network || fail network "$(nmcli -t -f STATE general 2>&1)"
[ "$(timedatectl show -p NTP --value)" = yes ] && pass clock-sync || fail clock-sync "systemd-timesyncd is off"
check bluetooth-service "not enabled" systemctl is-enabled bluetooth
check power-menu-allowed "polkit refuses" sh -c 'busctl call org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager CanPowerOff | grep -q yes'

# --- Apps for everyday files
for kind in inode/directory text/html image/png image/heic video/mp4 audio/mpeg application/pdf text/plain application/zip; do
    app="$(xdg-mime query default $kind 2>/dev/null)"
    found=""
    for d in ~/.local/share /usr/share; do [ -n "$app" ] && [ -f "$d/applications/$app" ] && found=1; done
    case "$app" in kitty* | foot*) found="" ;; esac  # a terminal isn't an answer
    [ -n "$found" ] && pass "opens $kind ($app)" || fail "opens $kind" "${app:-nothing} isn't an app for it"
done
echo rubbish > ~/check-trash && check trash "gio can't" gio trash ~/check-trash

# --- Looks
fc-match emoji | grep -qi emoji && pass emoji || fail emoji "$(fc-match emoji)"
fc-list | grep -qi 'nerd' && pass icons-font || fail icons-font "no Nerd Font for the bar"
for key in gtk-theme icon-theme cursor-theme; do
    name="$(timeout 5 gsettings get org.gnome.desktop.interface $key 2>/dev/null | tr -d "'")"
    case "$name" in Adwaita* | default | Default) pass "$key ($name)"; continue ;; esac
    if ls -d {/usr/share,~/.local/share}/{themes,icons}/"$name" ~/.{themes,icons}/"$name" 2>/dev/null | grep -q .; then pass "$key ($name)"; else fail "$key" "'$name' isn't installed"; fi
done
[ -n "$DISPLAY" ] && pass x11-apps || fail x11-apps "no Xwayland display"

# --- Anything that crashed since boot
crashed="$(systemctl --user --failed --no-legend --plain | cut -d' ' -f1 | tr '\n' ' ')$(systemctl --failed --no-legend --plain | cut -d' ' -f1 | tr '\n' ' ')"
[ -z "$crashed" ] && pass nothing-failed || fail nothing-failed "$crashed"
dumps="$(coredumpctl --no-legend list 2>/dev/null | awk '{print $(NF-1)}' | sort | uniq -c | tr '\n' ' ')"
[ -z "$dumps" ] && pass no-crashes || fail no-crashes "$dumps"
echo CHECK_DONE
