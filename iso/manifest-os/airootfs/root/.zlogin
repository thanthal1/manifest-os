# fix for screen readers
if grep -Fqa 'accessibility=' /proc/cmdline &> /dev/null; then
    setopt SINGLE_LINE_ZLE
fi

~/.automated_script.sh

# Manifest OS: on the primary console, bring the network up and show how to
# install. The rewrite branch has one front-end, `manifest-os provision`; the
# guided TUI and the graphical installer come back once the core is stable.
if [[ $(tty) == "/dev/tty1" && -z "${MANIFEST_NO_WELCOME:-}" ]]; then
    manifest-welcome
fi
