#!/usr/bin/env python3
"""Collect the source code of what's on an ISO, to publish next to it.

    iso/sources.py ISO [--out DIR]          the ISO, as iso/build.sh made it
    iso/sources.py --root DIR --name NAME   its unpacked live system instead

The GPL lets us share other projects' programs if we offer their source too:
that of exactly the versions on the ISO, for as long as we offer the ISO, and
for GPL-2.0 from the same place. Arch's own archive has only some of it. So a
release of the ISO needs these files attached:

    NAME-sources-1.tar, ...   the source, in files small enough for GitHub
    NAME-sources.txt          what's in which, and the checksums

What's on the ISO is read from the ISO: pacman's database, and the package files
it carries for installs. For each package Arch has the build script of every
version under a tag, which says where its source is and what its checksums are.
The Rust libraries that are built into a program come too, from its Cargo.lock.
Bedrock's are in iso/bedrock/sources.json.

A package is left out only if all its licenses are ones known to not ask for
source (PERMISSIVE): one too many does no harm. Nothing is run from the build
scripts, and nothing is uploaded. If anything is missing or doesn't fit its
checksum, it says what, and writes no files to publish.

Downloads are kept in iso/cache/sources, so a stopped run goes on where it was,
and the next ISO only needs what changed. Needs git, curl and zstd; for an ISO,
also bsdtar and unsquashfs.

--list   only say which packages' source is needed
--only   only these packages (their pkgbase), as a test: writes no files either
"""
import argparse
import concurrent.futures
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import tomllib
from pathlib import Path
from urllib.parse import quote, unquote, urlsplit

HERE = Path(__file__).resolve().parent
REPO = HERE.parent
CACHE = HERE / "cache/sources"
PACKAGING = "https://gitlab.archlinux.org/archlinux/packaging/packages"
ARCHIVE = "https://sources.archlinux.org/sources/packages"
# GitHub takes files under 2 GiB.
VOLUME = 1900 * 1024 * 1024

# Licenses that don't ask for the source. Anything else does, or might.
PERMISSIVE = re.compile(
    r"0BSD|Apache-2\.0( WITH LLVM-exception)?|APACHE|Apache|BSD|BSD-[1234]-Clause([-\w]*)?|BSL-1\.0|CC0-1\.0|curl"
    r"|FSFAP|FSFUL(LR)?(WD)?|FTL|HPND([-\w]*)?|ICU|IJG|ISC|JasPer-2\.0|libpng-2\.0|libtiff|MIT([-\w]*)?|NCSA"
    r"|OFL-1\.1([-\w]*)?|OLDAP-2\.8|OpenSSL|PSF-2\.0|Python-2\.0([.\d]*)?|SMLNJ|TCL|Unicode-3\.0|Unicode-DFS-2016"
    r"|Unlicense|X11([-\w]*)?|ZLIB|Zlib|ZPL-2\.1|blessing|bzip2-1\.0\.6"
)
HASHES = {"b2": "blake2b", "sha512": "sha512", "sha384": "sha384", "sha256": "sha256", "sha224": "sha224", "sha1": "sha1", "md5": "md5"}
SIGNATURE = (".sig", ".asc", ".sign")
# What build scripts take single commits out of a project's history with.
PICK = re.compile(r"\bgit\b[^\n#|;&]*?\s(?:cherry-pick|revert|show|format-patch|merge)\s([^\n#|;&>]*)")
# And with what they go to another version.
MOVE = re.compile(r"\bgit\b[^\n#|;&]*?\s(?:rebase|checkout|reset|switch)\s([^\n#|;&>]*)")
PICKED = re.compile(r"^\s*(?:local |declare -a )?_\w*(?:backport|revert|commit|pick)\w*=\(([^)]*)\)", re.M)
RUST = {"rust", "cargo", "cargo-c", "cargo-auditable", "maturin", "python-maturin", "python-setuptools-rust"}
# Languages whose libraries this can't collect.
UNSUPPORTED = {"go", "zig", "npm", "yarn", "pnpm", "cabal-install", "maven", "gradle"}
# Packages that are built with one of those, or with Rust but no Cargo.lock, and
# need nothing more: why, and which of their packages may be on the ISO for that.
COMPLETE = {
    "linux": ({"linux"}, "the Rust libraries that the kernel uses are in its own source"),
    "systemd": ({"systemd", "systemd-libs", "systemd-resolvconf", "systemd-sysvcompat"},
                "its Rust programs use no libraries but its own"),
    "kitty": ({"kitty-terminfo"}, "only its terminal description is on the ISO, which isn't built with Go"),
    "libcap": ({"libcap"}, "the Go libraries that its one Go program uses are in the same source"),
}
# For source that can't be had where the build script says: what has the same, and
# why. There's no checksum for that, so compare it with another copy first.
INSTEAD = {
    "https://pagure.io/newt/archive/r0-52-25/newt-r0-52-25.tar.gz": (
        "newt::git+https://pagure.io/newt.git#commit=9b9e7e8936f51f83a7259c5f0a9b4ff909cbd39a",
        "the project's repository at that release (its files are the same as in Debian's newt_0.52.25.orig.tar.xz)"),
    "git+https://git.gnu.org.ua/gdbm.git?signed#tag=v1.26": (
        None, "gdbm-1.26.tar.gz, the project's own release of that version"),
}
# Other places that have the same files. Only for files with a checksum, so it
# doesn't matter who has them there, and for signatures.
ELSEWHERE = [
    # GNU's own server is slow, and it asks to use its mirrors.
    (r"(?:https?|ftp)://ftp\.gnu\.org/(?:pub/)?gnu/(.*)", r"https://ftpmirror.gnu.org/gnu/\1"),
    (r"https://gmplib\.org/download/(gmp/.*)", r"https://ftpmirror.gnu.org/gnu/\1"),
    # Its certificate has expired.
    (r"https://(sg\.danny\.cz/.*)", r"http://\1"),
    # Gone from GitHub. Fedora keeps what it builds from.
    (r"https://github\.com/dcantrell/pyparted/releases/download/v3\.13\.0/(pyparted-3\.13\.0\.tar\.gz)",
     r"https://src.fedoraproject.org/repo/pkgs/pyparted/\1/sha512/a9162afdbee48de5474de98ae8c08df028d485e122fcafae8421dddd47c9ed00"
     r"d8dd9f40d854b14d4582483d8ea3469128a912491371385e4f18a0dbbbafbfd5/\1"),
    # Gone from its author's page, and from where we looked besides: kept here.
    (r"https://people\.redhat\.com/~heinzm/sw/dmraid/src/(dmraid-1\.0\.0\.rc16-3\.tar\.bz2)", rf"file://{HERE}/gone/\1"),
]
# Repositories without a commit that a build script gets and then doesn't use.
UNUSED = {
    "git+https://github.com/streambinder/vpnc.wiki.git": "the documentation it was for is in vpnc's own repository now",
}
GIT = ["git", "-c", "core.autocrlf=false", "-c", "core.eol=lf", "-c", "core.protectNTFS=false", "-c", "advice.detachedHead=false", "-c", "gc.auto=0"]


class Missing(Exception):
    """Source that couldn't be had, or isn't what it should be."""


def die(message):
    sys.exit(f"sources: {message}")


def run(args, **kw):
    done = subprocess.run([str(a) for a in args], stdout=subprocess.PIPE, stderr=subprocess.PIPE, **kw)
    if done.returncode:
        lines = done.stderr.decode(errors="replace").strip().splitlines()
        raise Missing(f"{args[0]} failed: {lines[-1] if lines else done.returncode}")
    return done.stdout


def digest(path, kind):
    with open(path, "rb") as f:
        return hashlib.file_digest(f, HASHES[kind]).hexdigest()


def key(text):
    return hashlib.sha256(text.encode()).hexdigest()[:20]


_turns = {}


def fetch(args, url):
    """Run a command that downloads from `url`: from Arch's GitLab, one at a time
    and not too often. It refuses everything for a while (429) otherwise."""
    if urlsplit(url).hostname != "gitlab.archlinux.org":
        return run(args)
    with lock("Arch's GitLab"):
        time.sleep(max(0, _turns.get("next", 0) - time.monotonic()))
        try:
            return run(args)
        finally:
            _turns["next"] = time.monotonic() + 3


_locks, _locks_lock = {}, threading.Lock()


def lock(name):
    """One lock per file or repository: packages share some."""
    with _locks_lock:
        return _locks.setdefault(name, threading.Lock())


# What's on the ISO

def fields(text, pattern):
    found = {}
    for name, value in re.findall(pattern, text, re.M):
        found.setdefault(name, []).append(value)
    return found


def installed(root):
    """(name, pkgbase, version, licenses) of each package in the live system."""
    entries = sorted((root / "var/lib/pacman/local").glob("*/desc"))
    if not entries:
        die(f"{root} has no pacman database")
    for desc in entries:
        found, current = {}, None
        for line in desc.read_text(encoding="utf-8").splitlines():
            if re.fullmatch(r"%\w+%", line):
                current = found.setdefault(line.strip("%"), [])
            elif line:
                current.append(line)
        name = found["NAME"][0]
        yield name, found.get("BASE", [name])[0], found["VERSION"][0], found.get("LICENSE", [])


def carried(root):
    """The same for the package files that installs use."""
    for file in sorted((root / "usr/share/manifest-os/pkg").glob("*.pkg.tar.zst")):
        # .PKGINFO is one of the first files, so this needn't unpack it all.
        with subprocess.Popen(["zstd", "-dcq", "--", str(file)], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as p:
            with tarfile.open(fileobj=p.stdout, mode="r|") as tar:
                text = next((tar.extractfile(m).read().decode() for m in tar if m.name == ".PKGINFO"), None)
            p.kill()
        if text is None:
            die(f"{file.name} has no .PKGINFO")
        info = fields(text, r"^(\w+) = (.*)$")
        name = info["pkgname"][0]
        yield name, info.get("pkgbase", [name])[0], info["pkgver"][0], info.get("license", [])


def needs_source(licenses):
    parts = [p.strip("() ") for text in licenses for p in re.split(r"\s+(?:AND|OR)\s+", text)]
    return not parts or not all(PERMISSIVE.fullmatch(p) for p in parts)


def needed(root):
    """{(pkgbase, version): {names, licenses}}, and how many packages there are."""
    bases, names = {}, set()
    for source in (installed(root), carried(root)):
        for name, base, version, licenses in source:
            names.add((name, version))
            if needs_source(licenses):
                entry = bases.setdefault((base, version), {"names": set(), "licenses": set()})
                entry["names"].add(name)
                entry["licenses"].update(licenses or ["not stated"])
    return dict(sorted(bases.items())), len(names)


def unpack(iso, into):
    """The parts of the ISO's live system that say what's on it."""
    for tool in ("bsdtar", "unsquashfs"):
        if not shutil.which(tool):
            die(f"{tool} is needed to read an ISO (pacman -S libarchive squashfs-tools)")
    try:
        run(["bsdtar", "-xf", iso, "-C", into, "arch/x86_64/airootfs.sfs"])
        run(["unsquashfs", "-q", "-n", "-no-xattrs", "-d", into / "root", into / "arch/x86_64/airootfs.sfs",
             "var/lib/pacman/local", "usr/share/manifest-os/pkg"])
    except Missing as e:
        die(f"couldn't read {iso}: {e}")
    return into / "root"


# Downloads

def download(url, sums):
    """The file at `url`, in the cache. `sums` are (kind, checksum) it must fit."""
    file = CACHE / "files" / key(url + "".join(s for _, s in sums))
    with lock(file):
        if not file.exists():
            file.parent.mkdir(parents=True, exist_ok=True)
            part = file.with_suffix(".part")
            signature = url.endswith(SIGNATURE)  # nice to have, so not worth a long wait
            places = [re.sub(old, new, url) for old, new in ELSEWHERE if (sums or signature) and re.fullmatch(old, url)]
            for place in [*places, url]:
                try:
                    fetch(["curl", "-fsSL", "--retry", "1" if signature else "6", "--retry-max-time", "4000", "--connect-timeout", "20",
                           "--speed-limit", "1000", "--speed-time", "60", "-o", part, "--", place], place)
                    for kind, expected in sums:
                        if digest(part, kind) != expected.lower():
                            part.unlink()
                            raise Missing(f"{url} doesn't fit its {kind} checksum")
                    break
                except Missing as e:
                    failure = e
            else:
                raise failure
            part.replace(file)
    return file


def everything(repo, url):
    """All branches and tags of `url`, with their history."""
    deeper = ["--unshallow"] if (repo / "shallow").exists() else []
    fetch([*GIT, "-C", repo, "fetch", "-q", "--force", *deeper, url, "+refs/heads/*:refs/heads/*", "+refs/tags/*:refs/tags/*"], url)
    (repo / "whole").touch()


def repository(url, ref):
    """A bare repository in the cache with `ref` (tag= or commit=) of `url`:
    (directory, commit, the name of the ref for it there)."""
    kind, _, name = ref.partition("=")
    if kind not in ("tag", "commit"):
        raise Missing(f"{url} is taken at '{ref or 'its newest commit'}', which can have changed since")
    repo = CACHE / "git" / key(url)
    mine = f"refs/wanted/{key(ref)}"
    with lock(repo):
        if not (repo / "HEAD").exists():
            run([*GIT, "init", "-q", "--bare", repo])
        git = [*GIT, "-C", repo]
        have = subprocess.run([*map(str, git), "rev-parse", "-q", "--verify", f"{mine}^{{commit}}"], capture_output=True)
        if have.returncode:
            wanted = f"refs/tags/{name}" if kind == "tag" else name
            for _ in range(2):  # servers have bad moments
                try:
                    fetch([*git, "fetch", "-q", "--no-tags", "--depth=1", url, f"+{wanted}:{mine}"], url)
                    break
                except Missing:
                    pass
            else:
                everything(repo, url)  # not every server gives out a single commit
                run([*git, "update-ref", mine, wanted])
        return repo, run([*git, "rev-parse", f"{mine}^{{commit}}"]).decode().strip(), mine


def archive(repo, ref, attributes=None):
    """`git archive` of a commit, into a file: projects can leave files out of
    that and change others, unless `attributes` say otherwise."""
    CACHE.mkdir(parents=True, exist_ok=True)
    handle, name = tempfile.mkstemp(dir=CACHE, suffix=".tar")
    os.close(handle)
    mine = repo / "info/attributes"
    with lock(repo):
        mine.parent.mkdir(exist_ok=True)
        try:
            if attributes:
                mine.write_text(attributes, newline="\n")
            run([*GIT, "-c", "core.abbrev=no", "-C", repo, "archive", "--format=tar", "-o", name, ref])
        except BaseException:
            os.unlink(name)
            raise
        finally:
            mine.unlink(missing_ok=True)
    return Path(name)


ALL_FILES = "* -export-ignore -export-subst\n"


def tar_of(repo, commit, out):
    """All files of a commit, as they are."""
    kept = CACHE / "commits" / f"{repo.name}-{commit}.tar.zst"
    with lock(kept):
        if not kept.exists():
            kept.parent.mkdir(exist_ok=True)
            tar = archive(repo, commit, ALL_FILES)
            try:
                part = kept.with_suffix(".part")
                run(["zstd", "-q", "-T0", "-10", "-f", "-o", part, "--", tar])
                part.replace(kept)
            finally:
                tar.unlink()
    link(kept, out)


def check_git(repo, ref, sums):
    """As makepkg checks a repository: the checksum of `git archive`. Since
    pacman 7.1 that's of all files, and before it was of what the project
    exports. A build script has the one that was made with it."""
    for kind, expected in sums:
        for attributes in (ALL_FILES, None, "* -export-ignore\n"):
            tar = archive(repo, ref, attributes)
            try:
                if digest(tar, kind) == expected.lower():
                    break
            finally:
                tar.unlink()
        else:
            raise Missing(f"it doesn't fit its {kind} checksum")


def submodules(repo, commit):
    """(address, commit) of each repository that a commit has inside it."""
    tree = run([*GIT, "-C", repo, "ls-tree", "-r", commit]).decode()
    if re.search(r"\tbootstrap\.conf$", tree, re.M):  # GNU's own way to say it
        text = run([*GIT, "-C", repo, "show", f"{commit}:bootstrap.conf"]).decode()
        if revision := re.search(r"^GNULIB_REVISION=(\w{40})\b", text, re.M):
            yield "gnulib", revision[1]
    commits = {path: sha for sha, path in re.findall(r"^160000 commit (\w+)\t(.*)$", tree, re.M)}
    if not commits:
        return
    listed = run([*GIT, "config", "--blob", f"{commit}:.gitmodules", "--list"], cwd=repo).decode()
    modules = {}
    for name, what, value in re.findall(r"^submodule\.(.*)\.(path|url)=(.*)$", listed, re.M):
        modules.setdefault(name, {})[what] = value
    for module in modules.values():
        if module.get("path") in commits and "url" in module:
            yield module["url"], commits[module["path"]]


# One package

def project(base):
    """What Arch's GitLab calls a package (devtools' gitlab_project_name_to_path)."""
    name = re.sub(r"([a-zA-Z0-9]+)\+([a-zA-Z]+)", r"\1-\2", base)
    name = re.sub(r"[^a-zA-Z0-9_.-]", "-", name.replace("+", "plus"))
    name = re.sub(r"[_-]{2,}", "-", name)
    return "unix-tree" if name == "tree" else name


def inside(folder, name):
    """`name` in `folder`, if it is a plain file name."""
    if not name or name in (".", "..") or re.search(r'[/\\:\0]', name):
        raise Missing(f"'{name}' isn't a file name")
    return folder / name


def link(file, to):
    to.unlink(missing_ok=True)
    try:
        os.link(file, to)  # so a file two packages use is in the bundle once
    except OSError:
        shutil.copyfile(file, to)


def crates_of(text):
    """The libraries a Cargo.lock names: files of crates.io, and repositories."""
    lockfile = tomllib.loads(text)
    old = lockfile.get("metadata", {})
    for package in lockfile.get("package", []):
        source = package.get("source", "")
        if source.startswith("registry+"):
            if "github.com/rust-lang/crates.io-index" not in source and "index.crates.io" not in source:
                raise Missing(f"{package['name']} comes from {source}")
            # Old ones have the checksums at the end.
            check = package.get("checksum") or old.get(f"checksum {package['name']} {package['version']} ({source})")
            if not check:
                raise Missing(f"{package['name']} {package['version']} has no checksum in Cargo.lock")
            yield "crate", package["name"], package["version"], check
        elif source.startswith("git+"):
            url, _, commit = source.removeprefix("git+").partition("#")
            yield "git", package["name"], url.split("?")[0], commit


def lock_files(folder, crates):
    """The Cargo.lock files in a package's source, without those of tests, and of
    `crates`: a library's own isn't used when a program is built with it."""
    aside = re.compile(r"(^|/)(tests?|examples?|fuzz|bench(es|marks)?|vendor)(/|$)", re.I)
    for file in sorted(folder.iterdir()):
        if file.name in crates or file.name.endswith(SIGNATURE):
            continue
        if file.name == "Cargo.lock":
            yield file.name, file.read_text(encoding="utf-8")
        elif file.name.endswith(".tar.zst"):
            with subprocess.Popen(["zstd", "-dcq", "--", str(file)], stdout=subprocess.PIPE) as p:
                with tarfile.open(fileobj=p.stdout, mode="r|") as tar:
                    yield from locks_in(tar, file.name, aside)
        elif re.search(r"\.(tar(\.\w+)?|tgz|tbz2|txz|crate)$", file.name):
            with tarfile.open(file) as tar:
                yield from locks_in(tar, file.name, aside)


def locks_in(tar, name, aside):
    for member in tar:
        if member.isreg() and member.name.rsplit("/", 1)[-1] == "Cargo.lock" and not aside.search(member.name):
            yield f"{name}/{member.name}", tar.extractfile(member).read().decode()


def collect(base, version, on_iso, work):
    """Everything to build one package from, in a folder of its own."""
    folder = work / "packages" / f"{base}-{version}".replace(":", "-")
    folder.mkdir(parents=True, exist_ok=True)
    notes = []
    tag = version.replace(":", "-").replace("~", ".")
    # Not with git, which takes several requests, and Arch's GitLab allows few.
    name = project(base)
    with tarfile.open(download(f"{PACKAGING}/{name}/-/archive/{tag}/{name}-{tag}.tar.gz", [])) as tar:
        for member in tar:
            member.name = member.name.partition("/")[2]
            if member.name:
                tar.extract(member, folder, filter="data")
    archived = f"{base}-{version}.src.tar.gz"
    if not (folder / ".SRCINFO").exists():
        # A few old ones. Reading the script would mean to run it, but Arch's
        # archive has those whole.
        file = download(f"{ARCHIVE}/{quote(archived)}", [])
        with tarfile.open(file) as tar:
            info = fields(tar.extractfile(f"{base}/.SRCINFO").read().decode(), r"^\s*(\w+) = (.*)$")
            if tar.extractfile(f"{base}/PKGBUILD").read() != (folder / "PKGBUILD").read_bytes():
                raise Missing("Arch's archive has another build script for it")
            names = {m.name.partition("/")[2] for m in tar}
        wanted = {file_name(e) for k, v in info.items() if re.fullmatch(r"source(_x86_64)?", k) for e in v}
        if wanted - names or {re.split(r"[<>=]", d)[0] for d in info.get("makedepends", [])} & (RUST | UNSUPPORTED):
            raise Missing("its build script has no .SRCINFO, and Arch's archive doesn't have all of it")
        link(file, inside(folder, archived.replace(":", "-")))
        return folder, [], [f"{archived.replace(':', '-')}, from {ARCHIVE}, has all of it"]
    info = fields((folder / ".SRCINFO").read_text(encoding="utf-8"), r"^\s*(\w+) = (.*)$")
    script = (folder / "PKGBUILD").read_text(encoding="utf-8")
    built = f"{info['epoch'][0]}:" if "epoch" in info else ""
    built += f"{info['pkgver'][0]}-{info['pkgrel'][0]}"
    if built != version:
        raise Missing(f"the build script under tag {tag} is for {built}")

    problems, repositories, later = [], [], []
    for suffix in ("", "_x86_64"):
        sources = info.get(f"source{suffix}", [])
        sums = {k: info[f"{k}sums{suffix}"] for k in HASHES if f"{k}sums{suffix}" in info}
        for i, entry in enumerate(sources):
            mine = [(k, v[i]) for k, v in sums.items() if i < len(v) and v[i] != "SKIP"]
            if re.match(r"(.*::)?git(\+\w+)?://[^#]*$", entry):
                later.append(entry)
                continue
            try:
                try:
                    notes += source(entry, mine, folder, script, repositories)
                except Missing:
                    if entry not in INSTEAD:
                        raise
                    other, what = INSTEAD[entry]
                    notes += source(other, [], folder, script, repositories) if other else []
                    notes.append(f"{entry} can't be had, so instead there's {what}")
            except (Missing, OSError) as e:
                problems.append(f"{entry}: {e}")
    # Those without a commit are submodules: the project that has them says which.
    for _ in range(len(later)):
        for entry in list(later):
            name, url = split_git(entry)[:2]
            found = {c for r, at, _ in repositories for u, c in submodules(r, at) if same_project(u, url)}
            if found:
                later.remove(entry)
            for commit in sorted(found):
                extra = f"{name}-{commit[:12]}" if len(found) > 1 else name
                try:
                    notes += source(f"{extra}::git+{url}#commit={commit}", [], folder, "", repositories)
                except (Missing, OSError) as e:
                    problems.append(f"{entry}: {e}")
    if repositories:
        try:
            from_history(script, repositories, folder / "commits")
        except Missing as e:
            problems.append(str(e))
    notes += [f"{entry} isn't used: {UNUSED[entry]}" for entry in later if entry in UNUSED]
    problems += [f"{entry}: nothing says which commit" for entry in later if entry not in UNUSED]
    if problems:
        # Arch's archive has a few of these packages whole, and keeps them.
        try:
            link(download(f"{ARCHIVE}/{quote(archived)}", []), inside(folder, archived.replace(":", "-")))
        except Missing:
            raise Missing("; ".join(problems)) from None
        notes.append(f"{archived.replace(':', '-')}, from {ARCHIVE}, has what isn't where the build script says anymore")

    tools = {re.split(r"[<>=]", d)[0] for d in info.get("makedepends", [])}
    names, why = COMPLETE.get(base, (set(), ""))
    if tools & UNSUPPORTED and on_iso <= names:
        notes.append(why)
    elif tools & UNSUPPORTED:
        raise Missing(f"it's built with {', '.join(sorted(tools & UNSUPPORTED))}, whose libraries this can't collect")
    libraries = set()
    if tools & RUST or re.search(r"\bcargo\b", script):
        entries = info.get("source", []) + info.get("source_x86_64", [])
        crates = {file_name(e) for e in entries if re.search(r"://(static\.)?crates\.io/", e)}
        locks = list(lock_files(folder, crates))
        if not locks and names and on_iso <= names:
            notes.append(why)
        elif not locks and not crates:
            raise Missing("it's built with Rust, and there's no Cargo.lock in its source")
        for _, text in locks:
            libraries.update(crates_of(text))
    return folder, sorted(libraries), notes


def file_name(entry):
    """What makepkg calls the file of a `source` line."""
    name, _, url = entry.rpartition("::")
    return name or unquote(url.split("#")[0].split("?")[0].rsplit("/", 1)[-1])


def picked(script):
    """The commits, and ranges of them, that a build script names to take single
    changes out of a project's history, and those that it goes to."""
    script = re.sub(r"(^|\s)#.*", "", script).replace("\\\n", " ")
    script = re.sub(r"\s(--mainline|--strategy|-[Xs])[ =]\S+", "", script)
    values = dict(re.findall(r"^\s*(\w+)=[\"']?([\w.-]+)[\"']?\s*$", script, re.M))

    def words(texts):
        for text in texts:
            for word in text.split(" -- ")[0].split():
                word = re.sub(r"\$(?:\{(\w+)\}|(\w+))", lambda m: values.get(m[1] or m[2], "$"), word.strip("'\""))
                if word and "$" not in word and not word.startswith("-"):
                    yield word

    changes = dict.fromkeys(words([*PICKED.findall(script), *PICK.findall(script)]))
    return list(changes), [w for w in dict.fromkeys(words(MOVE.findall(script))) if re.fullmatch(r"[0-9a-f]{7,40}", w)]


def find(word, repositories):
    """(repository, commits) that a build script means with `word`."""
    for alone in (True, False):
        for repo, _, url in repositories:
            git, mine = [*GIT, "-C", repo], f"refs/wanted/{key(word + ' and before')}"
            with lock(repo):
                try:
                    whole = (repo / "whole").exists()
                    if alone and not re.fullmatch(r"[0-9a-f]{40}", word):
                        continue
                    if alone and subprocess.run([*map(str, git), "rev-parse", "-q", "--verify", mine], capture_output=True).returncode:
                        # With the one before it, to see what it changes.
                        fetch([*git, "fetch", "-q", "--no-tags", *([] if whole else ["--depth=2"]), url, f"+{word}:{mine}"], url)
                    if not alone and not whole:
                        everything(repo, url)
                    if ".." in word:
                        return repo, run([*git, "rev-list", "--reverse", word, "--"]).decode().split()
                    return repo, [run([*git, "rev-parse", "-q", "--verify", f"{word}^{{commit}}"]).decode().strip()]
                except Missing:
                    pass
    raise Missing(f"its build script takes {word} out of the history, and that isn't there")


def from_history(script, repositories, folder):
    """What a build script takes out of the history: changes as patches in
    `folder`, and versions that it goes to whole."""
    changes, versions = picked(script)
    for word in changes:
        repo, commits = find(word, repositories)
        folder.mkdir(exist_ok=True)
        for commit in commits:
            text = run([*GIT, "-C", repo, "show", "--format=fuller", "--binary", "--full-index", "-m", "--first-parent", commit, "--"])
            (folder / f"{commit}.patch").write_bytes(text)
    for word in versions:
        repo, (commit,) = find(word, repositories)
        folder.mkdir(exist_ok=True)
        tar_of(repo, commit, folder / f"{commit}.tar.zst")


def split_git(entry):
    """(name, address, ref) of a repository in `source`."""
    name, _, url = entry.rpartition("::")
    url, _, ref = url.removeprefix("git+").partition("#")
    ref, url = ref.split("?")[0], url.split("?")[0]
    return name or url.rstrip("/").rsplit("/", 1)[-1].removesuffix(".git"), url, ref


def same_project(one, other):
    one, other = (u.rstrip("/").rsplit("/", 1)[-1].removesuffix(".git").lower() for u in (one, other))
    return one == other


def source(entry, sums, folder, script, repositories):
    """Put one line of a build script's `source` in `folder`."""
    name, _, url = entry.rpartition("::")
    if "://" not in url:
        if not inside(folder, file_name(entry)).exists():
            raise Missing("isn't with the build script")
        return []
    if hg := re.fullmatch(r"hg\+(https://hg\.mozilla\.org/[\w/.-]+)#(?:tag|revision)=([\w.-]+)", url):
        # The server makes an archive of it. The checksum is of the one that
        # Mercurial makes, which isn't the same file.
        file = f"{hg[1].rsplit('/', 1)[-1]}-{hg[2]}.zip"
        link(download(f"{hg[1]}/archive/{hg[2]}.zip", []), inside(folder, file))
        return [f"{file} is {hg[1]} at {hg[2]}, and isn't compared with the checksum in the build script"]
    if not url.startswith("git+") and not re.match(r"(https?|ftp)://", url):
        if not url.startswith("git://"):
            raise Missing("this can't download that kind of source")
    if url.startswith(("git+", "git://")):
        name, url, ref = split_git(entry)
        repo, commit, mine = repository(url, ref)
        check_git(repo, mine if ref.startswith("tag=") else commit, sums)
        tar_of(repo, commit, inside(folder, f"{name}.tar.zst"))
        repositories.append((repo, commit, url))
        return [f"{name}.tar.zst is {url} at {ref} ({commit})"]
    name = file_name(entry)
    signature = name.endswith(SIGNATURE)
    try:
        link(download(url, sums), inside(folder, name))
    except Missing:
        if signature:
            return [f"{name}, a signature, couldn't be downloaded"]
        raise
    return [] if sums or signature else [f"{name} has no checksum in the build script"]


def library(item, work):
    """One Rust library."""
    kind, name, where, check = item
    if kind == "crate":
        file = download(f"https://static.crates.io/crates/{name}/{name}-{where}.crate", [("sha256", check)])
        link(file, inside(work / "crates", f"{name}-{where}.crate"))
    else:
        repo, commit, _ = repository(where, f"commit={check}")
        project_name = where.rstrip("/").rsplit("/", 1)[-1].removesuffix(".git")
        out = inside(work / "crates", f"{project_name}-{commit[:12]}.tar.zst")
        with lock(out):  # one repository can have several libraries
            tar_of(repo, commit, out)


# Bedrock

def bedrock(work):
    """Bedrock's own source, our patches, and what its programs are built from."""
    pins = json.loads((HERE / "bedrock/sources.json").read_text(encoding="utf-8"))
    version = re.search(r'^pub const VERSION: &str = "(.*)";', (REPO / "src/bedrock.rs").read_text(encoding="utf-8"), re.M)[1]
    if pins["version"] != version:
        raise Missing(f"iso/bedrock/sources.json is for {pins['version']}, and src/bedrock.rs has {version}")
    folder = work / "bedrock"
    folder.mkdir(parents=True, exist_ok=True)
    script = (HERE / "bedrock/build.sh").read_text(encoding="utf-8")
    parts = list(pins["parts"])
    for name, url, variable in re.findall(r"^fetch (\w+) (\S+) \"\$(\w+)\"", script, re.M):
        parts.append({"name": name, "url": url, "commit": re.search(rf"^{variable}=(\w+)", script, re.M)[1]})
    notes = []
    for part in parts:
        if "commit" in part:
            repo, commit, _ = repository(part["url"], f"commit={part['commit']}")
            tar_of(repo, commit, inside(folder, f"{part['name']}.tar.zst"))
            notes.append(f"{part['name']}.tar.zst is {part['url']} at {part.get('tag', '')} ({commit})".replace("  ", " "))
        else:
            name = part["url"].rsplit("/", 1)[-1]
            link(download(part["url"], [("sha256", part["sha256"])]), inside(folder, name))
            notes.append(f"{name} is {part['url']}")
    ours = folder / "manifest-os-changes"
    ours.mkdir(exist_ok=True)
    for file in [HERE / "bedrock/build.sh", HERE / "bedrock/sources.json", *(HERE / "bedrock").glob("*.patch")]:
        shutil.copyfile(file, ours / file.name)
    return folder, notes


# The files to publish

README = """\
Source code of the software on {name}.iso.

packages/   One folder for each Arch Linux package: Arch's build script (PKGBUILD)
            with its patches, and the source files it names. A .tar.zst is a git
            repository at the commit in NAME-sources.txt. In commits/ are the
            changes and versions that the build script takes from its history.
crates/     The Rust libraries that are built into some of them.
bedrock/    Bedrock Linux, what its programs are built from, and our changes to
            it, with the script that puts them in (manifest-os-changes).

Each project's own license applies, and is in its source. Manifest OS itself is
at https://github.com/thanthal1/manifest-os and https://github.com/thanthal1/manifest.
"""


def size_of(path):
    return sum(f.stat().st_size + 1536 for f in path.rglob("*") if f.is_file()) if path.is_dir() else path.stat().st_size + 1536


def volumes(work):
    """Which folders go in which file, in order, so the same input gives the same."""
    parts = [work / "README.txt", work / "bedrock", *sorted((work / "packages").iterdir()), *sorted((work / "crates").iterdir())]
    current, size = [], 0
    for part in parts:
        if not part.exists():
            continue
        if (more := size_of(part)) > VOLUME:
            die(f"{part.name} is {more >> 20} MiB: too big for one file")
        if size + more > VOLUME:
            yield current
            current, size = [], 0
        current.append(part)
        size += more
    if current:
        yield current


def publish(name, work, out, index):
    out.mkdir(parents=True, exist_ok=True)
    for old in out.glob(f"{name}-sources*"):
        old.unlink()
    (work / "README.txt").write_text(README.format(name=name), encoding="utf-8", newline="\n")

    def plain(info):
        info.uid = info.gid = info.mtime = 0
        info.uname = info.gname = ""
        info.mode = 0o755 if info.isdir() or info.mode & 0o100 else 0o644
        return info

    made = []
    for number, parts in enumerate(volumes(work), 1):
        file = out / f"{name}-sources-{number}.tar"
        with tarfile.open(file, "w", format=tarfile.PAX_FORMAT) as tar:
            for part in parts:
                tar.add(part, f"{name}-sources/{part.relative_to(work).as_posix()}", filter=plain)
        inside_it = [p.name for p in parts if p.parent.name == "packages"]
        made.append((file, digest(file, "sha256"), inside_it))
        print(f"  {file.name}  {file.stat().st_size >> 20} MiB")
    where = {p: file.name for file, _, packages in made for p in packages}
    text = [f"Source code of the software on {name}.iso", "", "Files (sha256):"]
    text += [f"  {checksum}  {file.name}" for file, checksum, _ in made]
    text += ["", "Bedrock Linux (bedrock/):", *(f"  {n}" for n in index["bedrock"]), "", "Packages (packages/):"]
    for (base, version), entry in index["packages"].items():
        folder = f"{base}-{version}".replace(":", "-")
        text.append(f"  {base} {version}  [{', '.join(sorted(entry['licenses']))}]  {where[folder]}")
        others = sorted(entry["names"] - {base})
        text += [f"      packages: {', '.join(others)}"] if others else []
        text += [f"      {n}" for n in entry["notes"]]
    (out / f"{name}-sources.txt").write_text("\n".join(text) + "\n", encoding="utf-8", newline="\n")
    print(f"  {name}-sources.txt")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("iso", nargs="?", type=Path)
    p.add_argument("--root", type=Path)
    p.add_argument("--name")
    p.add_argument("--out", type=Path, default=HERE / "out")
    p.add_argument("--list", action="store_true")
    p.add_argument("--only", nargs="+", metavar="PKGBASE")
    p.add_argument("--jobs", type=int, default=6)
    a = p.parse_args()
    if bool(a.iso) == bool(a.root) or (a.root and not a.name):
        p.error("give an ISO, or --root and --name")
    for tool in ("git", "curl", "zstd"):
        if not shutil.which(tool):
            die(f"{tool} is needed")
    name = a.name or a.iso.name.removesuffix(".iso")
    CACHE.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(dir=CACHE) as tmp:
        bases, count = needed(a.root or unpack(a.iso, Path(tmp)))
    print(f"{name}: {count} packages, and the source of {len(bases)} is needed")
    if a.list:
        for (base, version), entry in bases.items():
            print(f"{base} {version}  [{', '.join(sorted(entry['licenses']))}]")
        return
    if a.only:
        bases = {k: v for k, v in bases.items() if k[0] in a.only}
        if unknown := set(a.only) - {base for base, _ in bases}:
            die(f"not needed for this ISO: {', '.join(sorted(unknown))}")

    # Made anew each time, of links into the cache, so nothing old stays in it.
    work = CACHE / "work" / (f"{name}-only" if a.only else name)
    shutil.rmtree(work, ignore_errors=True)
    (work / "crates").mkdir(parents=True)
    failed, libraries, done = [], set(), 0
    index = {"packages": bases, "bedrock": []}
    with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
        jobs = {pool.submit(collect, *k, entry["names"], work): k for k, entry in bases.items()}
        for job in concurrent.futures.as_completed(jobs):
            base, version = jobs[job]
            done += 1
            try:
                _, more, bases[base, version]["notes"] = job.result()
                libraries.update(more)
                print(f"[{done}/{len(bases)}] {base} {version}", flush=True)
            except Exception as e:  # any of them, so that one run finds them all
                failed.append(f"{base} {version}: {e}")
                print(f"[{done}/{len(bases)}] {base} {version}: MISSING: {e}", flush=True)
        print(f"{len(libraries)} Rust libraries", flush=True)
        jobs = {pool.submit(library, item, work): item for item in libraries}
        for job in concurrent.futures.as_completed(jobs):
            try:
                job.result()
            except Exception as e:
                failed.append(f"Rust library {jobs[job][1]}: {e}")
    if not a.only:
        try:
            _, index["bedrock"] = bedrock(work)
        except Exception as e:
            failed.append(f"Bedrock: {e}")
    if failed:
        print(f"\n{len(failed)} missing, so there's nothing to publish yet:", file=sys.stderr)
        for line in sorted(failed):
            print(f"  {line}", file=sys.stderr)
        sys.exit(1)
    if a.only:
        print(f"all there, in {work}")
        return
    publish(name, work, a.out, index)
    print(f"\nAttach these to the release of the ISO, from {a.out}, and keep them there as long as the ISO.")


if __name__ == "__main__":
    main()
