#!/usr/bin/env python3
"""Serve a VM test's files: serve.py PORT DIRECTORY CACHES

/alpine/..., /debian/..., /ubuntu/..., /fedora/..., /opensuse/... and /arch/... come from CACHES/alpine-cache and so on,
and from the distro's own mirror the first time, so a slow
network costs its minutes once. Package lists are asked for again after three
days, as the lists the Arch mirror serves are. apk and apt check the signatures
of what they get, whoever served it.
"""
import functools
import http.server
import os
import pathlib
import shutil
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

MIRRORS = {
    "alpine": "https://dl-cdn.alpinelinux.org/alpine/",
    "debian": "https://deb.debian.org/debian/",
    "ubuntu": "https://archive.ubuntu.com/ubuntu/",
    "opensuse": "https://download.opensuse.org/",
    "fedora": "https://dl.fedoraproject.org/pub/fedora/linux/",
    "arch": "https://geo.mirror.pkgbuild.com/",
}
port, directory, caches = int(sys.argv[1]), sys.argv[2], pathlib.Path(sys.argv[3])


def is_list(distro, name):
    """Whether it's a list of packages, which the next one takes the place of."""
    if distro in ("debian", "ubuntu"):
        return name.startswith("dists/") and "/by-hash/" not in name
    if distro == "arch":
        return name.endswith(".db") or name.startswith("iso/latest/")
    return name.endswith(("APKINDEX.tar.gz", "repodata/repomd.xml"))


def cached(distro, name):
    """The file for `name` of a distro's mirror, downloaded if it isn't here yet."""
    path = caches / f"{distro}-cache" / name
    old = is_list(distro, name) and path.exists() and time.time() - path.stat().st_mtime > 3 * 86400
    if path.exists() and not old:
        return path
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, part = tempfile.mkstemp(dir=path.parent, prefix=".part-")
    try:
        with os.fdopen(fd, "wb") as out, urllib.request.urlopen(MIRRORS[distro] + name, timeout=60) as got:
            shutil.copyfileobj(got, out)
            if got.length:  # what should still have come
                raise OSError("cut off")
        if name.endswith("/InRelease") and old and path.read_bytes() != pathlib.Path(part).read_bytes():
            # The lists it names are others than the ones kept with the old one.
            for f in path.parent.rglob("*"):
                if f.is_file() and "by-hash" not in f.parts and f != path and str(f) != part:
                    f.unlink()
        os.replace(part, path)
        if name.endswith("repodata/repomd.xml"):
            for f in path.parent.glob("repomd.xml.*"):
                f.unlink()  # the signature of the one before
    except BaseException:
        pathlib.Path(part).unlink(missing_ok=True)
        raise
    return path


class Handler(http.server.SimpleHTTPRequestHandler):
    def do_HEAD(self):  # zypper's first question
        self.do_GET() if self.path.lstrip("/").partition("/")[0] in MIRRORS else super().do_HEAD()

    def do_GET(self):
        distro, _, name = self.path.lstrip("/").partition("/")
        if distro not in MIRRORS:
            return super().do_GET()
        name = urllib.parse.unquote(name)
        if any(p in ("", ".", "..") for p in name.split("/")):
            return self.send_error(404)
        try:
            path = cached(distro, name)
        except urllib.error.HTTPError as e:
            if e.code == 404 and distro == "opensuse" and name.endswith(".rpm"):
                # Only the newest are there, so the lists kept here are too old.
                for repo in pathlib.PurePath(name).parents:
                    for part in (caches / "opensuse-cache" / repo / "repodata").glob("repomd.xml*"):
                        part.unlink()  # with its signature
            return self.send_error(e.code)
        except OSError as e:
            return self.send_error(502, str(e))
        self.send_response(200)
        self.send_header("Content-Length", str(path.stat().st_size))
        self.end_headers()
        if self.command == "HEAD":
            return
        with path.open("rb") as f:
            shutil.copyfileobj(f, self.wfile)


http.server.ThreadingHTTPServer(("127.0.0.1", port), functools.partial(Handler, directory=directory)).serve_forever()
