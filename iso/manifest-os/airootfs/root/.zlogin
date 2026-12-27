# fix for screen readers
if grep -Fqa 'accessibility=' /proc/cmdline &> /dev/null; then
    setopt SINGLE_LINE_ZLE
fi

~/.automated_script.sh

# Manifest OS: on the primary console, start the graphical installer inside
# the cage kiosk compositor. It's software-rendered, so it works without GPU
# acceleration (VMs without 3D, weak hardware). When it exits (the person chose
# the command line, or it couldn't start), show the welcome shell, which brings
# the network up and shows the `manifest-os provision` command.
#
# `manifest.text` on the kernel command line skips the graphical installer.
if [[ $(tty) == "/dev/tty1" && -z "${MANIFEST_NO_WELCOME:-}" ]]; then
    if ! grep -qa 'manifest.text' /proc/cmdline && command -v cage >/dev/null && command -v manifest-gui >/dev/null; then
        export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/0}"
        mkdir -p "$XDG_RUNTIME_DIR" && chmod 700 "$XDG_RUNTIME_DIR"
        export WLR_RENDERER=pixman WLR_NO_HARDWARE_CURSORS=1  # no GPU needed
        export GSK_RENDERER=cairo GDK_BACKEND=wayland
        # Its screens are the installer's to scale (with wlr-randr).
        export MANIFEST_OS_KIOSK=1
        # cage needs a seat. We're root on a VT, so start seatd and use it.
        if ! pgrep -x seatd >/dev/null; then
            seatd >/var/log/seatd.log 2>&1 &
            for _ in {1..250}; do [[ -S /run/seatd.sock ]] && break; sleep 0.02; done
        fi
        export LIBSEAT_BACKEND=seatd
        # GTK's output is only text: keep it, so a broken session leaves a trace.
        cage -s -- manifest-gui >/var/log/manifest-gui.log 2>&1
    fi
    manifest-welcome
fi
