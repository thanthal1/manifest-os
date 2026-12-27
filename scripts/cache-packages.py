#!/usr/bin/env python3
"""Fetch everything the bundled setups install, once, for the VM tests.

    scripts/cache-packages.py [--list | --offline] [--engine BIN] [SETUP.json ...]

Fills audit-results/pkg-cache, which scripts/vm-test.sh hands to every VM, so
testing a desktop doesn't download it again. Run it while the network is good;
run it again any time: it only fetches what's missing or has a new version, and
a stopped download goes on where it was.

The engine says what each setup asks for (`manifest packages`), and pacman adds
the dependencies, against an empty system of its own: nothing on this computer
changes, and it doesn't need root.

What's already on this computer isn't downloaded: the ISO build's packages, and
this system's own pacman cache. A derivative like CachyOS rebuilds some of
Arch's packages under the same file names, so a file is only taken when its
checksum is the one the repository lists.

--list     say what's missing and how big it is, and change nothing
--offline  only take what's already on this computer
--engine   the `manifest` binary to ask (default: the newest build of it here
           or in ../manifest)
"""
import argparse
import hashlib
import json
import os
import shutil
import signal
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
CACHE = REPO / "audit-results/pkg-cache"
STATE = REPO / "audit-results/pkg-cache-state"
SOURCES = [REPO / "iso/cache/pkg", REPO / "audit-results/desktop-lab/cache", Path("/var/cache/pacman/pkg")]
EXAMPLES = REPO.parent / "manifest/examples"


def die(message):
    sys.exit(f"cache-packages: {message}")


def run(*args, timeout=None, stdout=None, stderr=None):
    """Run a command; if it takes longer than `timeout`, stop it and everything
    it started, pacman's downloaders included."""
    args = [str(a) for a in args]
    with subprocess.Popen(args, text=True, stdout=stdout, stderr=stderr, start_new_session=True) as p:
        try:
            out, _ = p.communicate(timeout=timeout)
        except BaseException:
            os.killpg(p.pid, signal.SIGINT)
            p.wait()
            raise
    if p.returncode:
        raise subprocess.CalledProcessError(p.returncode, args)
    return subprocess.CompletedProcess(args, 0, out)


def newest_engine():
    built = [p for r in (REPO, REPO.parent / "manifest") for k in ("release", "debug") if (p := r / f"target/{k}/manifest").is_file()]
    return max(built, key=lambda p: p.stat().st_mtime) if built else die("build the engine first (cargo build in ../manifest)")


def wanted(engine, setup):
    """What the engine asks for, with what every Manifest OS install and
    scripts/vm-test/manifest.json add."""
    asked = json.loads(run(engine, "packages", setup, stdout=subprocess.PIPE).stdout)
    base = json.loads((REPO / "assets/base.json").read_text())
    test = json.loads((REPO / "scripts/vm-test/manifest.json").read_text())
    names = asked["packages"] + base.get("packages", []) + test["packages"] + ["base", "linux-firmware", "mkinitcpio", "sudo", "curl", "git", "grub", "efibootmgr", "os-prober"]
    if base.get("system", {}).get("zram"):
        names.append("zram-generator")
    return list(dict.fromkeys(names)), tuple(sorted(asked["repos"]))


def fastest(mirrorlist):
    """The servers in a mirror list, the ones that are quick right now first:
    on a slow evening they differ tenfold."""
    servers = [l.split("=", 1)[1].strip() for l in mirrorlist.read_text().splitlines() if l.startswith("Server")][:12]
    servers += [s for s in EXTRA_MIRRORS if s not in servers]

    def speed(server):
        url = server.replace("$repo", "extra").replace("$arch", "x86_64") + "/extra.db"
        got = subprocess.run(["curl", "-sfL", "--max-time", "6", "-o", "/dev/null", "-w", "%{speed_download}", url],
                             text=True, stdout=subprocess.PIPE).stdout
        return float(got or 0)
    # One at a time: together they'd measure each other.
    with ThreadPoolExecutor(4) as pool:
        timed = sorted(zip(pool.map(speed, servers), servers), reverse=True)
    print(f"fastest mirror now: {timed[0][1]} ({timed[0][0] / 1000:.0f} kB/s)", flush=True)
    return [s for _, s in timed]


EXTRA_MIRRORS = ["https://mirrors.xmission.com/archlinux/$repo/os/$arch", "https://mirrors.mit.edu/archlinux/$repo/os/$arch"]


class Pacman:
    """pacman on an empty system with the repositories a setup uses."""

    def __init__(self, repos, online):
        self.dir = STATE / ("-".join(("arch", *repos)))
        (self.dir / "db").mkdir(parents=True, exist_ok=True)
        arch = REPO / "iso/cache/mirrorlist"
        arch = arch if arch.is_file() else Path("/etc/pacman.d/mirrorlist")
        order = ["core", "extra"] + (["multilib"] if "multilib" in repos else [])
        # CachyOS's own setup script puts its repository before Arch's.
        order = (["cachyos"] if "cachyos" in repos else []) + order
        lines = ["[options]", "Architecture = x86_64", "SigLevel = Required DatabaseOptional", "ParallelDownloads = 5", "DisableDownloadTimeout"]
        for repo in order:
            lines += [f"[{repo}]", f"Include = {'/etc/pacman.d/cachyos-mirrorlist' if repo == 'cachyos' else arch}"]
        if online:
            quick = "\n".join(f"Server = {s}" for s in fastest(arch))
            lines = [quick if line == f"Include = {arch}" else line for line in lines]
        self.conf = self.dir / "pacman.conf"
        self.conf.write_text("\n".join(lines) + "\n")
        self.repos = order

    def refresh(self, online):
        """Get the repositories' package lists: this system's to start with,
        then newer ones if the network gives them within a minute."""
        sync = self.dir / "db/sync"
        sync.mkdir(exist_ok=True)
        for repo in self.repos:
            ours, theirs = sync / f"{repo}.db", Path(f"/var/lib/pacman/sync/{repo}.db")
            if theirs.is_file() and (not ours.is_file() or ours.stat().st_mtime < theirs.stat().st_mtime):
                shutil.copy2(theirs, ours)
        try:
            if online:
                self("-Sy", stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=60)
        except (subprocess.TimeoutExpired, subprocess.CalledProcessError):
            (self.dir / "db/db.lck").unlink(missing_ok=True)
            print("the network is slow: using the package lists already here, so some packages may be out of date", flush=True)

    def __call__(self, *args, **kw):
        # fakeroot, as checkupdates does: pacman insists on root to download.
        return run("fakeroot", "--", "pacman", *args, "--config", self.conf, "--dbpath", self.dir / "db",
                   "--cachedir", CACHE, "--logfile", "/dev/null", "--disable-sandbox", "--noconfirm", **kw)

    def checksums(self):
        sums = {}
        for db in (self.dir / "db/sync").glob("*.db"):
            text = run("bsdtar", "-xOf", db, "*/desc", stdout=subprocess.PIPE).stdout
            lines = iter(text.split("\n"))
            name = None
            for line in lines:
                if line == "%FILENAME%":
                    name = next(lines)
                elif line == "%SHA256SUM%" and name:
                    sums.setdefault(name, set()).add(next(lines))
        return sums


def sha256(path):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def take(name, sums, dry):
    """Copy a package this computer already has. Its signature comes along, or
    pacman would download the package again to get one."""
    for source in SOURCES:
        have, sig = source / name, source / f"{name}.sig"
        try:
            if not (have.is_file() and sig.is_file()) or sha256(have) not in sums.get(name, ()):
                continue
            for f in () if dry else (sig, have):
                part = CACHE / f".{f.name}.tmp"
                shutil.copyfile(f, part)
                part.rename(CACHE / f.name)
            return True
        except OSError:
            continue
    return False


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("setups", nargs="*", type=Path)
    how = ap.add_mutually_exclusive_group()
    how.add_argument("--list", action="store_true")
    how.add_argument("--offline", action="store_true")
    ap.add_argument("--engine", type=Path)
    opt = ap.parse_args()
    setups = opt.setups or sorted(EXAMPLES.glob("*.json"))
    if not setups:
        die(f"no setups in {EXAMPLES}")
    engine = opt.engine or newest_engine()
    CACHE.mkdir(parents=True, exist_ok=True)

    online = not (opt.offline or opt.list)
    failed, refreshed, sums = [], {}, {}
    for setup in setups:
        names, repos = wanted(engine, setup)
        if repos not in refreshed:
            refreshed[repos] = Pacman(repos, online)
            refreshed[repos].refresh(online)
            sums[repos] = refreshed[repos].checksums()
        pacman, known = refreshed[repos], sums[repos]
        if missing := [r for r in pacman.repos if not (pacman.dir / f"db/sync/{r}.db").is_file()]:
            print(f"{setup.stem}: no package list for {', '.join(missing)} here yet", flush=True)
            failed.append(setup.stem)
            continue
        # What isn't in the repositories comes from the AUR, built in the VM.
        available = set(pacman("-Slq", stdout=subprocess.PIPE).stdout.split())
        aur = [n for n in names if n not in available]
        listing = pacman("-Sp", "--print-format", "%f %s", *[n for n in names if n in available], stdout=subprocess.PIPE).stdout
        files = {f: int(size) for f, size in (line.rsplit(" ", 1) for line in listing.splitlines() if ".pkg.tar" in line)}
        missing = [f for f in files if not (CACHE / f).is_file() or not (CACHE / f"{f}.sig").is_file()]
        copied = [f for f in missing if take(f, known, dry=opt.list)]
        missing = [f for f in missing if f not in copied]
        print(f"{setup.stem}: {len(files)} packages; {len(files) - len(copied) - len(missing)} cached, "
              f"{len(copied)} already on this computer, {len(missing)} to download "
              f"({sum(files[f] for f in missing) / 1e6:.0f} MB)" + (f"; from the AUR: {' '.join(aur)}" if aur else ""), flush=True)
        if missing and not (opt.list or opt.offline):
            for attempt in range(5):
                try:
                    pacman("-Sw", *[n for n in names if n in available], stdout=subprocess.DEVNULL)
                    break
                except subprocess.CalledProcessError:
                    print(f"  download interrupted; trying again ({attempt + 1} of 5)", flush=True)
            else:
                failed.append(setup.stem)
    print(f"{CACHE}: {len(list(CACHE.glob('*.pkg.tar.zst')))} packages")
    if failed:
        die(f"couldn't fetch everything for: {', '.join(failed)}. Run it again to go on.")


if __name__ == "__main__":
    os.umask(0o022)
    try:
        main()
    except KeyboardInterrupt:
        sys.exit(130)
    except subprocess.CalledProcessError as e:
        die(f"`{' '.join(map(str, e.cmd[:6]))} …` failed ({e.returncode})")
