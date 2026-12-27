#!/usr/bin/env python3
"""What an install is busy with. `record` runs inside the VM until it's stopped,
and prints ten seconds of samples as a line. With the file those lines went to, it
says which programs were at work, or waiting for the disk, and when.
"""
import collections
import json
import os
import signal
import sys
import time

EVERY = 0.25


def cpu():
    """Seconds since the start: busy, waiting for the disk with nothing else to do, and idle."""
    v = [int(x) / os.sysconf("SC_CLK_TCK") for x in open("/proc/stat").readline().split()[1:9]]
    return [sum(v) - v[3] - v[4], v[4], v[3]]


def disk():
    """What the disks did so far: MB read, MB written and how often everything was put on it for good."""
    out = [0, 0, 0]
    for line in open("/proc/diskstats"):
        f = line.split()
        if f[2].startswith("vd") and not f[2][-1].isdigit():
            out = [out[0] + int(f[5]) / 2048, out[1] + int(f[9]) / 2048, out[2] + (int(f[18]) if len(f) > 18 else 0)]
    return out


def record():
    signal.signal(signal.SIGTERM, lambda *_: sys.exit())
    me, start = str(os.getpid()), time.monotonic()
    before, seen = cpu() + disk(), collections.Counter()
    n = 0
    while True:
        time.sleep(EVERY)
        n += 1
        for pid in filter(str.isdigit, os.listdir("/proc")):
            if pid == me:
                continue
            try:
                name, _, rest = open(f"/proc/{pid}/stat").read().partition("(")[2].rpartition(")")
                if rest.split()[0] in "RD" and not name.startswith("kworker"):
                    seen[f"{name}|{rest.split()[0]}"] += 1
            except OSError:
                pass
        if n % int(10 / EVERY) == 0:
            now = cpu() + disk()
            print(json.dumps({"at": round(time.monotonic() - start), "did": [round(b - a, 1) for a, b in zip(before, now)], "seen": dict(seen.most_common(12))}), flush=True)
            before, seen = now, collections.Counter()


def report(path):
    rows = [json.loads(line) for line in open(path) if line.startswith("{")]
    print("    until   busy  waits  idle (CPU s)   MB read  written  flushes   at work (R) or waiting (D), s")
    total = collections.Counter()
    for r in rows:
        total.update(r["seen"])
        top = "  ".join(f"{k.replace('|', ' ')} {v * EVERY:.0f}" for k, v in list(r["seen"].items())[:4])
        b, w, i, rd, wr, fl = r["did"]
        print(f"  {r['at']:5d} s {b:6.0f} {w:6.0f} {i:5.0f} {rd:18.0f} {wr:8.0f} {fl:8.0f}   {top}")
    print("  in all:")
    for k, v in total.most_common(25):
        print(f"  {v * EVERY:7.0f} s  {k.replace('|D', '  (waiting for the disk)').replace('|R', '')}")


record() if sys.argv[1] == "record" else report(sys.argv[1])
