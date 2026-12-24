"""hammer.py ETC SECONDS: use the files test.sh made from many processes at once."""
import collections, errno, multiprocessing, os, random, sys, time

etc, seconds = sys.argv[1], float(sys.argv[2])
files = [(f"{etc}/l{i}", f"local {i}\n") for i in range(1, 201)]
files += [(f"{etc}/g{i}", f"global {i}\n") for i in range(1, 101)]


def note(seen, what, error):
    seen[f"{what}: {errno.errorcode.get(error.errno, error.errno)}"] += 1


def read(seen, k):
    path, want = random.choice(files)
    try:
        fd = os.open(path, os.O_RDONLY)
    except OSError as e:
        return note(seen, "open", e)
    try:
        if os.read(fd, 100).decode() != want:
            seen["another file's contents"] += 1
    except OSError as e:
        note(seen, "read", e)
    try:
        os.close(fd)
    except OSError as e:
        note(seen, "close", e)


def list_folder(seen, k):
    try:
        os.listdir(random.choice([etc, etc + "/d"]))
    except OSError as e:
        note(seen, "list", e)


def replace_shared(seen, k):
    """What usermod does with passwd+ and passwd."""
    new, old = f"{etc}/shared{k}+", f"{etc}/shared{k}"
    try:
        with open(new, "w") as f:
            f.write("x" * 9000)
        os.rename(new, old)
        with open(old) as f:
            if f.read() != "x" * 9000:
                seen["other contents after a rename"] += 1
    except OSError as e:
        note(seen, "rename", e)


def work(job, k, results):
    seen, end, times = collections.Counter(), time.time() + seconds, 0
    while time.time() < end:
        job(seen, k)
        times += 1
    results.put((job.__name__, times, seen))


fork = multiprocessing.get_context("fork")
failed = False
for title, jobs in (("listing folders", [read] * 6 + [list_folder] * 3), ("replacing shared files", [read] * 6 + [replace_shared] * 3)):
    results = fork.Queue()
    workers = [fork.Process(target=work, args=(job, k, results)) for k, job in enumerate(jobs)]
    for w in workers:
        w.start()
    seen, times = collections.Counter(), collections.Counter()
    for _ in workers:
        name, n, s = results.get()
        times[name] += n
        seen.update(s)
    failed |= bool(seen)
    did = ", ".join(f"{n} {name}" for name, n in times.items())
    print(f"  {title} ({did}): " + (", ".join(f"{n}x {what}" for what, n in seen.items()) or "no errors"), flush=True)
sys.exit(failed)
