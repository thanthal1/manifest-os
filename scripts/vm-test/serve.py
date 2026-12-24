#!/usr/bin/env python3
"""Serve a VM test's files: serve.py PORT DIRECTORY CACHE

/alpine/... comes from CACHE, and from Alpine's own mirror the first time, so a
slow network costs its four minutes once. Alpine's package lists are asked for
again after three days, as the lists the Arch mirror serves are. apk checks the
signatures of what it gets, whoever served it.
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
import urllib.request

ALPINE = "https://dl-cdn.alpinelinux.org/alpine/"
port, directory, cache = int(sys.argv[1]), sys.argv[2], pathlib.Path(sys.argv[3])


def cached(name):
    """The file for `name` under /alpine, downloaded if it isn't here yet."""
    path = cache / name
    old = name.endswith("APKINDEX.tar.gz") and path.exists() and time.time() - path.stat().st_mtime > 3 * 86400
    if path.exists() and not old:
        return path
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, part = tempfile.mkstemp(dir=path.parent, prefix=".part-")
    try:
        with os.fdopen(fd, "wb") as out, urllib.request.urlopen(ALPINE + name, timeout=60) as got:
            shutil.copyfileobj(got, out)
            if got.length:  # what should still have come
                raise OSError("cut off")
        os.replace(part, path)
    except BaseException:
        os.unlink(part)
        raise
    return path


class Handler(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        if not self.path.startswith("/alpine/"):
            return super().do_GET()
        name = self.path.removeprefix("/alpine/")
        if any(p in ("", ".", "..") for p in name.split("/")):
            return self.send_error(404)
        try:
            path = cached(name)
        except urllib.error.HTTPError as e:
            return self.send_error(e.code)
        except OSError as e:
            return self.send_error(502, str(e))
        self.send_response(200)
        self.send_header("Content-Length", str(path.stat().st_size))
        self.end_headers()
        with path.open("rb") as f:
            shutil.copyfileobj(f, self.wfile)


http.server.ThreadingHTTPServer(("127.0.0.1", port), functools.partial(Handler, directory=directory)).serve_forever()
