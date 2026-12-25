"""Uses the graphical programs the way a person does. scripts/gui-test.py runs
this next to it, in a kiosk compositor.

Controls are found by what they are and what they're called, through the same
interface a screen reader uses (AT-SPI), so a new layout doesn't break a test,
and a control a screen reader can't name fails one. They're then clicked with a
mouse and typed into with a keyboard, both real to the compositor, so a control
that's covered, off the screen or switched off fails too.
"""
import array
import os
import socket
import struct
import subprocess
import tempfile
import time

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib  # noqa: E402

WAIT = 10  # seconds for something to appear


class Failed(Exception):
    pass


class Input:
    """A mouse and a keyboard, over the compositor's virtual-input protocols."""

    KEYS = {"esc": 1, "backspace": 14, "tab": 15, "enter": 28, "ctrl": 29, "shift": 42, "space": 57, "up": 103,
            "left": 105, "right": 106, "end": 107, "down": 108}
    ROWS = [(2, "1234567890-=", "!@#$%^&*()_+"), (16, "qwertyuiop[]", "QWERTYUIOP{}"),
            (30, "asdfghjkl;'`", 'ASDFGHJKL:"~'), (44, "zxcvbnm,./", "ZXCVBNM<>?")]
    KEYMAP = ('xkb_keymap { xkb_keycodes { include "evdev+aliases(qwerty)" }; xkb_types { include "complete" }; '
              'xkb_compat { include "complete" }; xkb_symbols { include "pc+us+inet(evdev)" }; };\0').encode()

    def __init__(self, width=1280, height=720):
        self.size = (width, height)
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"]))
        self.start = time.monotonic()
        # Objects are numbered without gaps. 1: display, 2: registry, 3: the
        # "handled" reply, reused; 4: seat, 5 and 6: the managers, 7: mouse,
        # 8: keyboard.
        self._send(1, 1, struct.pack("=I", 2))
        offered = {}
        for obj, op, body in self._until_synced():
            if obj == 2 and op == 0:
                name, n = struct.unpack_from("=II", body)
                offered[body[8:8 + n - 1].decode()] = name
        for new, interface in (4, "wl_seat"), (5, "zwlr_virtual_pointer_manager_v1"), (6, "zwp_virtual_keyboard_manager_v1"):
            if interface not in offered:
                raise Failed(f"the compositor has no {interface}")
            text = interface.encode() + b"\0"
            self._send(2, 0, struct.pack("=II", offered[interface], len(text)) + text + b"\0" * (-len(text) % 4)
                       + struct.pack("=II", 1, new))
        self._send(5, 0, struct.pack("=II", 4, 7))
        self._send(6, 0, struct.pack("=II", 4, 8))
        with tempfile.TemporaryFile() as f:
            f.write(self.KEYMAP)
            f.flush()
            self._send(8, 0, struct.pack("=II", 1, len(self.KEYMAP)), f.fileno())
        self._until_synced()

    def _send(self, obj, op, body, fd=None):
        message = struct.pack("=II", obj, (len(body) + 8) << 16 | op) + body
        extra = [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", [fd]))] if fd is not None else []
        self.sock.sendmsg([message], extra)

    def _read(self, n):
        data = b""
        while len(data) < n:
            more = self.sock.recv(n - len(data))
            if not more:
                raise Failed("the compositor hung up")
            data += more
        return data

    def _until_synced(self):
        """Everything the compositor said until it had handled what was sent."""
        self._send(1, 0, struct.pack("=I", 3))
        said = []
        while True:
            obj, word = struct.unpack("=II", self._read(8))
            body = self._read((word >> 16) - 8)
            if obj == 1 and word & 0xFFFF == 0:
                raise Failed(f"the compositor refused something: {body!r}")
            if obj == 3:
                return said
            said.append((obj, word & 0xFFFF, body))

    def _now(self):
        return int((time.monotonic() - self.start) * 1000)

    def move(self, x, y):
        self._send(7, 1, struct.pack("=IIIII", self._now(), int(x), int(y), *self.size))
        self._send(7, 4, b"")
        self._until_synced()

    def click(self, x, y):
        self.move(x, y)
        time.sleep(0.05)
        for state in 1, 0:
            self._send(7, 2, struct.pack("=III", self._now(), 0x110, state))
            self._send(7, 4, b"")
            self._until_synced()
            time.sleep(0.03)

    def scroll(self, x, y, amount):
        self.move(x, y)
        self._send(7, 5, struct.pack("=I", 0))
        self._send(7, 3, struct.pack("=IIi", self._now(), 0, int(amount * 256)))
        self._send(7, 4, b"")
        self._until_synced()

    def key(self, name, modifier=None):
        held = {"shift": 1, "ctrl": 4}.get(modifier, 0)
        codes = ([self.KEYS[modifier]] if modifier else []) + [self.KEYS.get(name, name)]
        self._send(8, 2, struct.pack("=IIII", held, 0, 0, 0))
        for code, state in [(c, 1) for c in codes] + [(c, 0) for c in reversed(codes)]:
            self._send(8, 1, struct.pack("=III", self._now(), code, state))
        self._send(8, 2, struct.pack("=IIII", 0, 0, 0, 0))
        self._until_synced()
        time.sleep(0.01)

    def type(self, text):
        for c in text:
            if c == " ":
                self.key("space")
                continue
            for first, plain, shifted in self.ROWS:
                if c in plain:
                    self.key(first + plain.index(c))
                    break
                if c in shifted:
                    self.key(first + shifted.index(c), "shift")
                    break
            else:
                raise Failed(f"can't type {c!r}")


def showing(node, seen=None):
    """`node` and what's in it, leaving out what isn't on the page: earlier pages
    and closed lists are hundreds of controls, and each question about one is a
    round trip to the installer."""
    seen = set() if seen is None else seen
    yield node
    for i in range(node.get_child_count()):
        child = node.get_child_at_index(i)
        # GTK can list the page on show in the place of a hidden one, too.
        if child is None or child.path in seen or not child.get_state_set().contains(Atspi.StateType.SHOWING):
            continue
        seen.add(child.path)
        yield from showing(child, seen)


class Program:
    def __init__(self, pictures, name):
        self.pictures, self.name = pictures, name
        self.shots = 0
        self.app = self.wait_for(f"{name} to start", self._find_app, 20)
        self.input = Input()

    def _find_app(self):
        desktop = Atspi.get_desktop(0)
        for i in range(desktop.get_child_count()):
            app = desktop.get_child_at_index(i)
            if app is not None and app.get_name() == self.name and app.get_child_count():
                return app
        return None

    def wait_for(self, what, check, seconds=WAIT):
        end = time.monotonic() + seconds
        while True:
            try:
                found = check()
            except GLib.Error:  # the page changed while it was being read
                found = None
            if found:
                return found
            if time.monotonic() > end:
                raise Failed(f"waited {seconds} seconds for {what}")
            time.sleep(0.1)

    def nodes(self):
        # Look afresh: what's remembered outlives a page or dialog that's gone.
        self.app.clear_cache()
        return list(showing(self.app))

    def all(self, role, name=None):
        return [n for n in self.nodes() if n.get_role_name() == role and (name is None or n.get_name() == name)]

    def one(self, role, name):
        """The control of that kind with that name, once it's there."""
        found = self.wait_for(f"a {role} called “{name}”", lambda: self.all(role, name))
        if len(found) > 1:
            raise Failed(f"{len(found)} {role}s are called “{name}”")
        return found[0]

    def says(self, text, seconds=WAIT):
        """Wait until some text on the page has `text` in it."""
        self.wait_for(f"the text “{text}”", lambda: any(text in n.get_name() for n in self.all("label")), seconds)

    def everything_said(self):
        """All the text on the page, scrolled out of view or not."""
        return self.wait_for("the text on the page", lambda: "\n".join(n.get_name() for n in self.all("label")))

    def page(self, title):
        self.wait_for(f"the page “{title}”", lambda: self.all("grouping", title))

    @staticmethod
    def usable(node):
        return node.get_state_set().contains(Atspi.StateType.SENSITIVE)

    @staticmethod
    def box(node):
        area = node.get_component_iface()
        if area is None:  # gone, or never drawn
            return 0, 0, 0, 0
        r = area.get_extents(Atspi.CoordType.WINDOW)
        return r.x, r.y, r.width, r.height

    def reach(self, node):
        """Scroll `node` into view; where its middle is."""
        pane = node.get_parent()
        while pane is not None and pane.get_role_name() != "scroll pane":
            pane = pane.get_parent()
        for _ in range(60):
            x, y, w, h = self.box(node)
            if pane is None:
                return x + w / 2, y + h / 2
            px, py, pw, ph = self.box(pane)
            if y >= py and y + h <= py + ph:
                return x + w / 2, y + h / 2
            self.input.scroll(px + pw / 2, py + ph / 2, 40 if y + h > py + ph else -40)
            time.sleep(0.06)
        raise Failed(f"“{node.get_name()}” can't be scrolled into view")

    def click(self, role, name):
        for last in False, True:
            node = self.one(role, name)
            try:
                self.wait_for(f"“{name}” to be usable", lambda: self.usable(node))
                self.input.click(*self.reach(node))
                break
            except GLib.Error:  # the page was drawn again since: it's another one
                if last:
                    raise
        time.sleep(0.15)
        return node

    def button(self, name):
        self.click("button", name)

    def field(self, name):
        """What `name` is typed into."""
        kinds = "text", "password text", "spin button"
        found = self.wait_for(f"a field called “{name}”", lambda: [n for n in self.nodes() if n.get_role_name() in kinds and n.get_name() == name])
        if len(found) > 1:
            raise Failed(f"{len(found)} fields are called “{name}”")
        return found[0]

    def fill(self, name, text):
        """Replace what's in a field, as typing over it does."""
        node = self.field(name)
        x, y = self.reach(node)
        left, _, _, _ = self.box(node)
        # The left end: a number's right one has its − and + buttons.
        self.input.click(left + 14, y)
        time.sleep(0.1)
        self.input.key(30, "ctrl")  # Ctrl+A
        self.input.key("backspace")
        self.input.type(text)
        if node.get_role_name() == "spin button":
            self.input.key("tab")
            self.wait_for(f"“{name}” to be {text}", lambda: node.get_value_iface().get_current_value() == float(text), 3)
        elif node.get_role_name() == "text":
            self.wait_for(f"“{name}” to be “{text}”", lambda: self.typed(node) == text, 3)

    @staticmethod
    def typed(node):
        text = node.get_text_iface()
        return Atspi.Text.get_text(text, 0, Atspi.Text.get_character_count(text))

    def is_on(self, node):
        return node.get_state_set().contains(Atspi.StateType.CHECKED)

    def switch(self, name, stays=False):
        """Flip a switch, the row's own or the one in it. With `stays`, it's
        one that goes back by itself."""
        def knob():
            # Once a section is open, its switch is called after everything in it.
            named = [n for n in self.all("switch") if n.get_name() == name or n.get_name().startswith(name + " ")]
            return next((n for n in named if "toggle" in self.actions(n)), None)
        for last in False, True:
            node = self.wait_for(f"a switch called “{name}”", knob)
            try:
                before = self.is_on(node)
                self.input.click(*self.reach(node))
                break
            except GLib.Error:  # the page was drawn again since: it's another one
                if last:
                    raise
        if stays:
            time.sleep(1)
        self.wait_for(f"“{name}” to " + ("go back" if stays else "flip"), lambda: knob() and (self.is_on(knob()) != before) != stays, 3)

    expand = switch  # an optional section opens when it's switched on

    def choose(self, name, nth):
        """Pick the `nth` choice (from 0) of a drop-down list, with the keyboard."""
        self.click("combo box", name)
        time.sleep(0.4)
        # It opens on the current choice, which isn't always the first.
        for _ in range(12):
            self.input.key("up")
        for _ in range(nth):
            self.input.key("down")
        self.input.key("enter")
        time.sleep(0.3)

    def disk_name(self, model):
        rows = self.wait_for(f"a disk called “{model}”",
                             lambda: [n for n in self.all("list item") if n.get_name().startswith(model)])
        return rows[0].get_name()

    def disk(self, model):
        name = self.disk_name(model)
        self.click("list item", name)
        self.wait_for(f"“{name}” to be chosen", lambda: self.is_on(self.one("radio button", name)), 3)

    def erase(self):
        """Press the button that starts the install, whatever disk it names."""
        def button():
            return next((n for n in self.all("button") if n.get_name().startswith("Erase ")), None)
        self.button(self.wait_for("the button that starts the install", button).get_name())

    @staticmethod
    def actions(node):
        iface, names = node.get_action_iface(), []
        for i in range(iface.get_n_actions() if iface else 0):
            try:
                names.append(iface.get_action_name(i))
            except GLib.Error:  # gone since it was counted
                break
        return names

    def shot(self, name):
        self.shots += 1
        subprocess.run(["grim", os.path.join(self.pictures, f"{self.shots:02}-{name}.png")], check=True)

    def dump(self):
        """What's on the page, for working out what a test should look for."""
        skip = ("clipboard.", "selection.", "link.", "menu.", "misc.", "text.", "window.", "default.")
        for n in self.nodes():
            actions = self.actions(n)
            actions = [a for a in actions if not a.startswith(skip)]
            if n.get_name() or actions or n.get_role_name() not in ("panel", "grouping", "label"):
                print(f"  {n.get_role_name()} “{n.get_name()[:80]}” {actions} {self.box(n)}{'' if self.usable(n) else ' off'}")
