#!/usr/bin/env python3
"""Use an installed setup the way a person would, and report what doesn't work.

  scripts/desktop-test.py RESULTS-DIR sway|niri|hyprland|plasma|aqua

RESULTS-DIR is what scripts/vm-test.sh --keep left behind. This boots its disk
(as a throwaway snapshot), logs in on its login screen as `tester`, takes a
screenshot with the keyboard, locks and unlocks the screen, plugs in a USB
stick, opens a terminal with the keyboard, and runs
scripts/vm-test/desktop-check.sh from that stick. Pictures of each step land in
RESULTS-DIR/desktop, and the exit status says whether everything passed.
"""
import argparse, http.server, json, pathlib, shutil, socket, struct, subprocess, sys, threading, time, zlib

PASSWORD = "test1234"  # the test installs' account, see scripts/vm-open.sh
REPO = pathlib.Path(__file__).resolve().parent.parent
PLAIN = {" ": "spc", "-": "minus", ".": "dot", "/": "slash"}
SHIFTED = {"_": "minus", ">": "dot", "*": "8"}

# Each bundled setup's login manager and its shortcuts for a picture of the
# whole screen, locking, and a terminal.
DESKTOPS = {
    "sway": ("greetd", "shift+print", "meta_l+l", "meta_l+ret"),
    "niri": ("greetd", "shift+print", "meta_l+esc", "meta_l+ret"),
    "hyprland": ("sddm", "shift+print", "meta_l+l", "meta_l+ret"),
    "aqua": ("aqua", "meta_l+print", "meta_l+esc", "meta_l+ret"),
    "plasma": ("sddm", "shift+print", "meta_l+l", "ctrl+alt+t"),
}


class Screen:
    """What the VM shows, read from QEMU's VNC display: with 3D graphics,
    QEMU's own screendump has nothing to save."""

    def __init__(self, path):
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect(str(path))
        self.read(12)
        self.s.sendall(b"RFB 003.008\n")
        self.read(self.read(1)[0])
        self.s.sendall(b"\x01")  # no password
        self.read(4)
        self.s.sendall(b"\x01")
        self.size = struct.unpack(">HH", self.read(4))
        self.read(16)
        self.read(struct.unpack(">I", self.read(4))[0])
        self.s.sendall(struct.pack(">BxxxBBBBHHHBBBxxx", 0, 32, 24, 0, 1, 255, 255, 255, 16, 8, 0))
        self.s.sendall(struct.pack(">BxHii", 2, 2, 0, -223))  # raw pixels, and word of a new size
        self.pixels = bytearray(self.size[0] * self.size[1] * 4)

    def read(self, n):
        out = bytearray()
        while len(out) < n:
            got = self.s.recv(n - len(out))
            if not got:
                raise EOFError("the VM's screen closed")
            out += got
        return bytes(out)

    def save(self, path):
        for _ in range(3):
            self.s.sendall(struct.pack(">BBHHHH", 3, 0, 0, 0, *self.size))
            if self.update():
                break
        w, h = self.size
        rows = bytearray()
        for y in range(h):
            row = self.pixels[y * w * 4 : (y + 1) * w * 4]
            rgb = bytearray(w * 3)
            rgb[0::3], rgb[1::3], rgb[2::3] = row[2::4], row[1::4], row[0::4]
            rows += b"\0" + rgb
        chunk = lambda kind, d: struct.pack(">I", len(d)) + kind + d + struct.pack(">I", zlib.crc32(kind + d))
        path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                         + chunk(b"IDAT", zlib.compress(bytes(rows), 3)) + chunk(b"IEND", b""))

    def update(self):
        """Take in one update. False if the screen only changed size."""
        while (kind := self.read(1)[0]) != 0:
            if kind == 3:
                self.read(3)
                self.read(struct.unpack(">I", self.read(4))[0])
            elif kind != 2:
                raise ValueError(f"unexpected VNC message {kind}")
        drew = False
        for _ in range(struct.unpack(">xH", self.read(3))[0]):
            x, y, w, h, encoding = struct.unpack(">HHHHi", self.read(12))
            if encoding == -223:
                self.size, drew = (w, h), False
                self.pixels = bytearray(w * h * 4)
                continue
            data, wide, drew = self.read(w * h * 4), self.size[0], True
            for r in range(h):
                at = ((y + r) * wide + x) * 4
                self.pixels[at : at + w * 4] = data[r * w * 4 : (r + 1) * w * 4]
        return drew


class Machine:
    def __init__(self, folder, out):
        self.out, self.shots = out, 0
        firmware = []
        if (folder / "vars.fd").exists():
            shutil.copy(folder / "vars.fd", out / "vars.fd")
            firmware = ["-drive", "if=pflash,format=raw,readonly=on,file=/usr/share/edk2/x64/OVMF_CODE.4m.fd",
                        "-drive", f"if=pflash,format=raw,file={out}/vars.fd"]
        sock = out / "qmp.sock"
        sock.unlink(missing_ok=True)
        self.process = subprocess.Popen(
            ["qemu-system-x86_64", "-enable-kvm", "-cpu", "host", "-m", "4096", "-smp", "4", *firmware,
             "-drive", f"file={folder}/disk.raw,if=none,id=target,format=raw,snapshot=on",
             "-device", "virtio-blk-pci,drive=target,serial=manifest-target",
             "-device", "virtio-vga-gl", "-display", "egl-headless", "-vnc", f"unix:{out}/vnc.sock", "-nic", "user,model=virtio-net-pci",
             "-device", "qemu-xhci,id=usb", "-device", "usb-tablet",
             "-audiodev", "none,id=snd", "-device", "intel-hda", "-device", "hda-duplex,audiodev=snd",
             "-drive", f"file=fat:ro:{out}/stick,if=none,id=stick,format=raw,readonly=on",
             "-serial", f"file:{out}/serial.log", "-qmp", f"unix:{sock},server,nowait"],
            stderr=open(out / "qemu.log", "w"))
        for _ in range(50):
            time.sleep(0.2)
            if sock.exists():
                break
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.connect(str(sock))
        self.stream = self.socket.makefile("rw")
        self.stream.readline()
        self.qmp("qmp_capabilities")
        self.screen = Screen(out / "vnc.sock")

    def qmp(self, command, **arguments):
        self.stream.write(json.dumps({"execute": command, "arguments": arguments}) + "\n")
        self.stream.flush()
        while True:
            reply = json.loads(self.stream.readline())
            if "error" in reply:
                raise RuntimeError(f"{command}: {reply['error']['desc']}")
            if "return" in reply:
                return reply["return"]

    def key(self, combo):
        self.qmp("send-key", keys=[{"type": "qcode", "data": k} for k in combo.split("+")])
        time.sleep(0.05)

    def type(self, text):
        for c in text:
            if c in SHIFTED:
                self.key("shift+" + SHIFTED[c])
            else:
                self.key(("shift+" + c.lower()) if c.isupper() else PLAIN.get(c, c))

    def shot(self, name):
        self.shots += 1
        self.screen.save(self.out / f"{self.shots:02}-{name}.png")

    def wait_serial(self, text, limit):
        end = time.time() + limit
        while time.time() < end:
            if text in (self.out / "serial.log").read_text(errors="replace"):
                return True
            time.sleep(1)
        return False


def main():
    options = argparse.ArgumentParser()
    options.add_argument("folder", type=pathlib.Path)
    options.add_argument("desktop", choices=list(DESKTOPS))
    options.add_argument("--settle", type=int, help="seconds to give the desktop after logging in")
    a = options.parse_args()
    settle = a.settle or (40 if a.desktop == "plasma" else 22)  # Plasma's first start is long
    login, picture, lock, terminal = DESKTOPS[a.desktop]
    out = a.folder.resolve() / "desktop"
    shutil.rmtree(out, ignore_errors=True)
    (out / "stick").mkdir(parents=True)
    shutil.copy(REPO / "scripts/vm-test/desktop-check.sh", out / "stick/check.sh")

    report, arrived = [], threading.Event()

    class Receiver(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            report.append(self.rfile.read(int(self.headers["Content-Length"])).decode(errors="replace"))
            self.send_response(200)
            self.end_headers()
            arrived.set()

        def log_message(self, *_):
            pass

    server = http.server.HTTPServer(("127.0.0.1", 0), Receiver)
    threading.Thread(target=server.serve_forever, daemon=True).start()

    (out / "stick/send.sh").write_text(
        f'bash "$(dirname "$0")/check.sh" 2>&1 | curl -s --data-binary @- http://10.0.2.2:{server.server_address[1]}/\n')

    vm = Machine(a.folder.resolve(), out)
    try:
        if not vm.wait_serial("login:", 150):
            vm.shot("no-login-prompt")
            sys.exit("the system didn't finish starting: see " + str(out))
        time.sleep(8)
        vm.shot("login-screen")
        if login == "greetd":
            vm.type("tester")
            vm.key("ret")
            time.sleep(1.5)
        vm.type(PASSWORD)
        vm.shot("password-typed")
        vm.key("ret")
        time.sleep(settle)
        vm.shot("desktop")

        vm.key(picture)
        time.sleep(6 if a.desktop == "plasma" else 3)
        vm.shot("after-screenshot-key")

        vm.key(lock)
        time.sleep(4)
        vm.shot("locked")
        vm.type(PASSWORD)
        vm.key("ret")
        time.sleep(4)
        vm.shot("unlocked")

        vm.qmp("device_add", driver="usb-storage", bus="usb.0", drive="stick", id="stick", removable=True)
        time.sleep(5)
        vm.key(terminal)
        time.sleep(5)
        # Only characters that the test install's British layout and a US one
        # have in the same place, but for shift+2: that types " on one and @ on
        # the other, which tells the check which layout the desktop got.
        for line in ("ls -d /run/media/*/* > /tmp/automounted", "echo x22x > /tmp/typed", "udisksctl mount -b /dev/sda1"):
            before, two, after = line.partition("22")
            vm.type(before)
            if two:
                vm.key("shift+2")
                vm.key("shift+2")
            vm.type(after)
            vm.key("ret")
            time.sleep(1.5)
        vm.type("bash /run/media/*/*/send.sh")
        vm.shot("terminal")
        vm.key("ret")
        done = arrived.wait(150)
        vm.shot("after-check")
        text = report[0] if report else ""
        (out / "report.txt").write_text(text)
        print(text or "no report came back")
        failed = text.count("\nFAIL ")
        print(f"\n{text.count(chr(10) + 'PASS ')} passed, {failed} failed; pictures in {out}")
        sys.exit(0 if done and "CHECK_DONE" in text and not failed else 1)
    finally:
        try:
            vm.qmp("quit")
        except Exception:
            vm.process.terminate()
        vm.process.wait()


if __name__ == "__main__":
    main()
