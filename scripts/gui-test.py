#!/usr/bin/env python3
"""Try the graphical installer and System Snapshots on this computer, without
changing anything.

    scripts/gui-test.py [--no-build] [TEST ...]      (--list names the tests)

Each test runs the real installer in the live system's kiosk compositor,
drawing to memory, and uses it with a mouse and a keyboard (see
scripts/gui-test/drive.py): it walks the pages, gets things wrong, presses
“Erase … and install”, and checks the plan that comes out, which the real
`manifest-os provision --dry-run` must then accept.

Nothing on this computer can be changed by it. The tests run in a sandbox
(bubblewrap) with the system read-only, no disks, no network and no way to
become root, and there `manifest-os`, `lsblk`, `curl` and `systemctl` are
stand-ins: the disks are made up, and the install only reports progress. So is
`pkexec`, which System Snapshots does everything with.

Pictures and logs go to audit-results/gui-test-<time>/<test>/. Needs bwrap,
grim, python-gobject and at-spi2-core. cage is taken from the ISO's packages
(iso/cache/pkg) if it isn't installed.
"""
import argparse
import os
import shutil
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
HERE = REPO / "scripts/gui-test"
EXAMPLES = REPO.parent / "manifest/examples"
TOOLS = REPO / "audit-results/gui-test-tools"
PACKAGES = ["cage", "wlroots0.20", "libliftoff", "xcb-util-errors"]
AT_ONCE = 6  # each is mostly one busy core
LONGEST = 150  # seconds for one test


def die(message):
    sys.exit(f"gui-test: {message}")


def tools():
    """Where cage is, if it has to be brought along."""
    if shutil.which("cage"):
        return None
    if not (TOOLS / "usr/bin/cage").is_file():
        TOOLS.mkdir(parents=True, exist_ok=True)
        for name in PACKAGES:
            found = sorted((REPO / "iso/cache/pkg").glob(f"{name}-[0-9]*.pkg.tar.zst"))
            if not found:
                die(f"install cage, or build the ISO once: {name} isn't in iso/cache/pkg")
            subprocess.run(["bsdtar", "-xf", found[-1], "-C", TOOLS, "usr"], check=True)
    return TOOLS


def sandbox(out, built, brought, firmware, root=False):
    """The command that runs something with nothing real to break."""
    args = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
            "--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin", "--symlink", "usr/bin", "/sbin",
            "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib", "/lib64", "--ro-bind", "/etc", "/etc",
            "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/run", "--tmpfs", "/tmp",
            "--ro-bind", HERE, "/test", "--ro-bind", built, "/built", "--ro-bind", EXAMPLES, "/bundled",
            "--bind", out, "/out"]
    if firmware == "uefi":
        args += ["--dir", "/sys/firmware/efi"]
    if root:
        # In here only: the installer looks into disks when it's root.
        args += ["--uid", "0", "--gid", "0"]
    path = "/test/stand-ins:/usr/bin"
    if brought:
        args += ["--ro-bind", brought, "/tools"]
        path = "/test/stand-ins:/tools/usr/bin:/usr/bin"
    for key, value in {"PATH": path, "HOME": "/tmp", "LANG": "C.UTF-8", "XDG_RUNTIME_DIR": "/run", "NO_AT_BRIDGE": "0"}.items():
        args += ["--setenv", key, value]
    return [str(a) for a in args]


def run(name, firmware, results, built, brought):
    out = results / name
    out.mkdir(parents=True)
    began = time.monotonic()
    with open(out / "test.log", "w") as log:
        try:
            code = subprocess.run([*sandbox(out, built, brought, firmware, name == "beside"), "dbus-run-session", "--",
                                   "python3", "-I", "-W", "ignore", "/test/tests.py", name],
                                  stdin=subprocess.DEVNULL, stdout=log, stderr=log, timeout=LONGEST).returncode
        except subprocess.TimeoutExpired:
            code = f"none after {LONGEST} s"
    said = (out / "result.txt").read_text() if (out / "result.txt").is_file() else f"no result (exit {code}): see {out}/test.log"
    return name, said.strip(), time.monotonic() - began


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("tests", nargs="*", metavar="TEST")
    ap.add_argument("--no-build", action="store_true")
    ap.add_argument("--list", action="store_true")
    opt = ap.parse_args()
    # Every bundled setup gets a test of its own.
    setups = [f"setup:{p.stem}" for p in sorted(EXAMPLES.glob("*.json"))]
    tests = {"everything": "uefi", "beside": "uefi", "asks": "uefi", "elsewhere": "uefi", "bases": "uefi", "mistakes": "bios", "offline": "bios", "wifi": "uefi", "failures": "bios", "no-disk": "bios",
             "answers": "uefi", "points": "uefi", "snapshots": "uefi", "snapshots-wrong": "uefi", "snapshots-follow": "uefi",
             **{s: "uefi" for s in setups}}
    if opt.list:
        print("\n".join(tests))
        return
    if unknown := [t for t in opt.tests if t not in tests]:
        die(f"no test called {', '.join(unknown)} (--list names them)")
    for need in "bwrap", "grim", "bsdtar", "dbus-run-session":
        shutil.which(need) or die(f"needs {need}")
    if not opt.no_build:
        subprocess.run(["cargo", "build", "--quiet", "--features", "gui"], cwd=REPO, check=True)
    brought = tools()
    results = REPO / f"audit-results/gui-test-{time.strftime('%Y%m%d-%H%M%S')}"
    built = results / "built"
    built.mkdir(parents=True)
    for binary in "manifest-gui", "manifest-os", "manifest-snapshots":
        shutil.copy2(REPO / "target/debug" / binary, built)
    chosen = opt.tests or list(tests)
    with ThreadPoolExecutor(AT_ONCE) as pool:
        done = list(pool.map(lambda t: run(t, tests[t], results, built, brought), chosen))
    for name, said, took in done:
        print(f"{'PASS' if said == 'ok' else 'FAIL'} {name} ({took:.0f} s)" + ("" if said == "ok" else f"\n     {said}"))
    failed = sum(said != "ok" for _, said, _ in done)
    print(f"{len(done) - failed} passed, {failed} failed; pictures in {results}")
    sys.exit(bool(failed))


if __name__ == "__main__":
    main()
