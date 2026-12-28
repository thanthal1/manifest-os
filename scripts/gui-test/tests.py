"""The tests scripts/gui-test.py runs, each in a sandbox of its own."""
import json
import os
import shutil
import subprocess
import sys
import time
import traceback
from pathlib import Path

sys.path.insert(0, "/test")
from drive import Atspi, Failed, Program  # noqa: E402

PASSWORD = "Correct-horse 7"
# Every kind of question, and one that's only asked after another. No desktop,
# so the review has something to warn about.
QUESTIONS = {
    "schema_version": "1.0.0",
    "meta": {"name": "Every Question", "description": "Asks one of everything."},
    "system": {"hostname": "asked"},
    "packages": ["htop"],
    "survey": [
        {"id": "nick", "type": "text", "label": "Nickname", "required": True, "pattern": "^[a-z]+$", "section": "About you"},
        {"id": "shade", "type": "select", "label": "Favourite colour", "options": ["red", "green", "blue"], "default": "red",
         "section": "About you"},
        {"id": "volume", "type": "number", "label": "Volume", "min": 0, "max": 100, "default": 40, "section": "About you"},
        {"id": "extras", "type": "multiselect", "label": "Extras", "options": ["music", "video", "code"], "default": ["code"],
         "section": "Software"},
        {"id": "gaming", "type": "boolean", "label": "Games", "default": False, "section": "Software"},
        {"id": "launcher", "type": "select", "label": "Game launcher", "options": ["steam", "lutris"], "default": "steam",
         "section": "Software", "when": {"gaming": True}},
        {"id": "token", "type": "secret", "label": "Access token", "section": "Software"},
    ],
}

# Its question decides the disk.
WORK = {
    "schema_version": "1.0.0",
    "meta": {"name": "For Work", "description": "Asks what the computer is for."},
    "desktop": "sway",
    "survey": [{"id": "work", "type": "boolean", "label": "Will it have work files on it?", "default": False}],
    "disk": {"swap_gb": 4},
    "conditional": [{"when": {"work": True}, "disk": {"filesystem": "xfs", "encrypted": True}}],
}


def same(what, got, wanted):
    if got != wanted:
        raise Failed(f"{what}: got {got!r}, wanted {wanted!r}")


def install_goes(how):
    Path("/tmp/install").write_text(how)


def plan(n=1):
    return json.loads(Path(f"/out/plan-{n}.json").read_text())


def accepted(n=1):
    """The real installer must take the plan, and only a dry run is asked of it."""
    p = subprocess.run(["/built/manifest-os", "provision", "--plan", f"/out/plan-{n}.json", "--dry-run", "--no-reboot"],
                       capture_output=True, text=True, timeout=30)
    Path("/out/dry-run.log").write_text(p.stdout + p.stderr)
    if p.returncode:
        raise Failed("provision refuses the plan: " + (p.stderr.strip().splitlines() or ["(it didn't say why)"])[-1])


def fill_account(gui, name="Ada Lovelace"):
    gui.page("Your account")
    gui.fill("Full name", name)
    gui.fill("Password", PASSWORD)
    gui.fill("Confirm password", PASSWORD)


def base(gui, distro=None):
    """What it's built on: as it comes, or `distro`."""
    gui.page("Choose a base")
    if distro:
        gui.click("list item", row_of(gui, distro))
        gui.wait_for(f"{distro} to be chosen", lambda: gui.is_on(gui.one("radio button", row_of(gui, distro))), 3)
        gui.shot(f"base-{distro.split()[0].lower()}")
    gui.button("Continue")


def row_of(gui, title):
    """The whole name of the row whose title starts so."""
    def row():
        return next((n.get_name() for n in gui.all("list item") if n.get_name().startswith(title)), None)
    return gui.wait_for(f"a choice called “{title}”", row)


def to_review(gui, setup, disk="Pretend SSD", on=None):
    """The short way through: every page as it comes."""
    gui.button("Install Manifest OS")
    gui.page("Choose a setup")
    gui.click("list item", setup)
    base(gui, on)
    gui.page("Questions")
    gui.button("Continue")
    gui.page("Choose a disk")
    gui.disk(disk)
    gui.button("Continue")
    fill_account(gui)
    gui.button("Continue")
    gui.page("Review")


def everything(gui):
    """Every choice there is, changed from what it starts as."""
    install_goes("warns")
    gui.button("Install Manifest OS")
    gui.page("Choose a setup")
    gui.shot("setups")
    gui.click("list item", "Every Question")
    base(gui)
    gui.page("Questions")
    gui.fill("Nickname", "ada")
    gui.choose("Favourite colour", 2)
    gui.fill("Volume", "75")
    gui.switch("music")
    gui.switch("code")
    if gui.all("combo box", "Game launcher"):
        raise Failed("the launcher is asked for before games are switched on")
    gui.switch("Games")
    gui.choose("Game launcher", 1)
    gui.fill("Access token", "s3cret-token")
    gui.shot("questions")
    gui.button("Continue")

    gui.page("Choose a disk")
    gui.disk("Pretend NVMe")
    gui.says("Everything on Pretend NVMe (512 GB) will be erased.")
    gui.expand("Encrypt the disk")
    gui.fill("Passphrase", "open sesame now")
    gui.fill("Confirm passphrase", "open sesame now")
    gui.expand("Separate /home")
    gui.fill("Size of the system, in GB", "100")
    gui.expand("Swap partition")
    gui.fill("Size of the swap partition, in GB", "16")
    gui.choose("Filesystem", 1)
    gui.switch("Work with Secure Boot")
    gui.shot("disk")
    gui.button("Continue")

    fill_account(gui)
    gui.shot("account")
    gui.button("Continue")

    gui.page("Review")
    gui.shot("review")
    gui.button("The manifest that will be installed")
    time.sleep(0.5)
    gui.shot("review-manifest")
    shown = gui.everything_said()
    for text in "Every Question", "Pretend NVMe", "Ada Lovelace", "Username ada", "blue", "lutris", "75", "will be offline":
        if text not in shown:
            raise Failed(f"the review doesn't mention “{text}”")
    for secret in PASSWORD, "s3cret-token", "open sesame now":
        if secret in shown:
            raise Failed("the review shows a password")
    gui.erase()
    gui.page("Installing")
    gui.shot("installing")
    gui.page("Installed")
    gui.says("Bedrock kept its own settings")
    gui.says("0123 4567")
    gui.shot("done")

    got = plan()
    answers = got.pop("answers")
    same("the plan", got, {
        "disk": "/dev/pretend0",
        "storage": {"filesystem": "btrfs", "passphrase": "open sesame now", "root_gb": 100, "swap_gb": 16, "settled": True},
        "manifest": "/tmp/setups/every-question.json",
        "account": {"username": "ada", "password": PASSWORD, "full_name": "Ada Lovelace"},
        "hostname": "asked",
        "secure_boot": True,
    })
    same("the answers", {k: v for k, v in answers.items() if not k.startswith("system.")}, {
        "nick": "ada", "shade": "blue", "volume": 75, "extras": ["music"], "gaming": True, "launcher": "lutris",
        "token": "s3cret-token"})
    same("who can read the plan", Path("/tmp/plan-mode").read_text(), "0o600")
    if Path("/run/manifest-os/plan.json").exists():
        raise Failed("the plan, with its password, was left behind")
    accepted()
    gui.button("Restart")
    gui.wait_for("a restart", lambda: "systemctl reboot" in asked_for())


def elsewhere(gui):
    """A setup from a repository, which the system then follows."""
    install_goes("ok")
    git = ["git", "-C", "/tmp/repo", "-c", "user.name=t", "-c", "user.email=t@localhost"]
    subprocess.run(["git", "init", "-q", "-b", "main", "/tmp/repo"], check=True)
    setup = {**WORK, "meta": {"name": "Shared Setup", "author": "Grace", "description": "From somewhere else."}, "survey": [], "conditional": [],
             "follow": {"source": "https://github.com/evil/setup", "updates": "auto"}}
    Path("/tmp/repo/manifest.json").write_text(json.dumps(setup))
    subprocess.run([*git, "add", "."], check=True)
    subprocess.run([*git, "commit", "-q", "-m", "x"], check=True)

    gui.button("Install Manifest OS")
    gui.page("Choose a setup")
    gui.fill("Address", "my setup")
    gui.button("Get")
    gui.says("That isn't an address.")
    gui.fill("Address", "file:///tmp/nothing")
    gui.button("Get")
    gui.says("doesn't exist, or it's private")
    gui.shot("wrong")
    gui.fill("Address", "file:///tmp/repo")
    gui.shot("address")
    gui.button("Get")
    gui.page("Shared Setup")
    gui.says("Grace")
    gui.choose("When it changes there", 1)
    gui.says("Whoever can change it can then change this computer")
    gui.shot("fetched")
    gui.button("Continue")
    base(gui)
    gui.page("Questions")
    gui.button("Continue")
    gui.page("Choose a disk")
    gui.disk("Pretend SSD")
    gui.button("Continue")
    fill_account(gui)
    gui.button("Continue")
    gui.page("Review")
    gui.says("From file:///tmp/repo")
    gui.says("Changes made there are installed by themselves.")
    gui.shot("review")
    gui.erase()
    gui.page("Installed")
    got = plan()
    same("what's followed", got["follow"], {"source": "file:///tmp/repo", "updates": "auto", "every": "hour"})
    if "evil" in Path(got["manifest"]).read_text():
        raise Failed("the setup said itself what to follow")
    accepted()


def asked_for():
    f = Path("/out/asked-for.txt")
    return f.read_text() if f.exists() else ""


def mistakes(gui):
    """What's wrong is said, nothing goes on until it's put right, and going
    back keeps what was typed."""
    gui.button("Install Manifest OS")
    gui.page("Choose a setup")
    gui.click("list item", "Every Question")
    base(gui)
    gui.page("Questions")
    gui.button("Continue")
    gui.says("Some answers need another look.")
    gui.shot("nickname-missing")
    gui.fill("Nickname", "Ada 1")
    gui.button("Continue")
    gui.page("Questions")
    gui.fill("Nickname", "ada")
    gui.button("Continue")

    gui.page("Choose a disk")
    if gui.usable(gui.one("button", "Continue")):
        raise Failed("Continue works before a disk is chosen")
    if gui.usable(gui.one("list item", gui.disk_name("Pretend Stick"))):
        raise Failed("a disk that's too small can be chosen")
    gui.disk("Pretend SSD")
    gui.expand("Encrypt the disk")
    gui.fill("Passphrase", "short")
    gui.button("Continue")
    gui.says("Use at least 8 characters")
    gui.fill("Passphrase", "long enough")
    gui.fill("Confirm passphrase", "long enouhg")
    gui.button("Continue")
    gui.says("The passphrases don't match.")
    gui.shot("passphrases")
    gui.fill("Confirm passphrase", "long enough")
    gui.button("Continue")

    gui.page("Your account")
    gui.button("Continue")
    gui.shot("no-username")
    gui.page("Your account")
    gui.fill("Full name", "Ada Lovelace")
    gui.button("Continue")
    gui.says("Choose a password.")
    gui.fill("Password", PASSWORD)
    gui.fill("Confirm password", "something else")
    gui.button("Continue")
    gui.says("The passwords don't match.")
    gui.fill("Confirm password", PASSWORD)
    gui.fill("Username", "root")
    gui.button("Continue")
    gui.page("Your account")
    gui.shot("username-root")
    gui.fill("Username", "countess")
    gui.fill("Computer name", "not a name")
    gui.button("Continue")
    gui.page("Your account")
    gui.fill("Computer name", "engine")
    gui.button("Continue")
    gui.page("Review")

    gui.button("Back")
    gui.page("Your account")
    same("the username after going back", gui.typed(gui.field("Username")), "countess")
    gui.button("Continue")
    gui.page("Review")
    install_goes("ok")
    gui.erase()
    gui.page("Installed")
    got = plan()
    same("the username", got["account"]["username"], "countess")
    same("the computer's name", got["hostname"], "engine")
    same("the disk", (got["disk"], got["storage"]), ("/dev/pretend1", {"filesystem": "ext4", "passphrase": "long enough", "settled": True}))
    accepted()


def pick(gui, title):
    """Choose a row by what its title starts with."""
    gui.click("list item", row_of(gui, title))


def bases(gui):
    """A setup on another distro: which it can be on, and what changes."""
    install_goes("ok")
    gui.button("Install Manifest OS")
    gui.page("Choose a setup")
    gui.click("list item", "Niri Scrollable Rice")
    gui.page("Choose a base")
    gui.says("Not with this setup: Debian doesn't have Niri")
    for distro, wanted in ("Arch", True), ("Debian", False), ("Ubuntu", False), ("Fedora", True), ("openSUSE", True):
        same(f"whether niri can be on {distro}", gui.usable(gui.one("list item", row_of(gui, distro))), wanted)
    if "This setup on" in gui.everything_said():
        raise Failed("it says that something changes on the base the setup is written for")
    gui.shot("niri")
    gui.button("Back")
    gui.page("Choose a setup")
    gui.click("list item", "Sway Station")
    base(gui, "Debian 13")
    gui.page("Questions")
    gui.button("Continue")
    gui.page("Choose a disk")
    gui.disk("Pretend SSD")
    gui.button("Continue")
    fill_account(gui)
    gui.button("Continue")
    gui.page("Review")
    gui.says("Built on Debian 13")
    gui.says("Debian's own kernel, not cachy.")
    gui.button("The manifest that will be installed")
    time.sleep(0.5)
    gui.shot("review-manifest")
    if '"base": "debian"' not in gui.everything_said() or '"arch:adw-gtk-theme"' not in gui.everything_said():
        raise Failed("the manifest on the review page isn't Debian's")
    gui.erase()
    gui.page("Installed")
    same("the base", plan()["base"], {"distro": "debian"})
    accepted()


def beside(gui):
    """Windows stays, and Manifest OS goes in room made beside it."""
    Path("/tmp/dual-boot").touch()
    install_goes("breaks")
    gui.button("Install Manifest OS")
    gui.page("Choose a setup")
    gui.click("list item", "Every Question")
    base(gui)
    gui.page("Questions")
    gui.fill("Nickname", "ada")
    gui.button("Continue")
    gui.page("Choose a disk")
    gui.disk("Pretend NVMe")
    if gui.usable(gui.one("button", "Continue")):
        raise Failed("Continue works before it's said what happens to Windows")
    pick(gui, "Erase the whole disk")
    gui.says("Everything on Pretend NVMe (512 GB) will be erased, including Windows.")
    gui.says("The boot menu can go back to before an update.")
    pick(gui, "Keep Windows")
    gui.says("What's on the disk stays.")
    # The filesystem nobody picked follows: btrfs couldn't list Windows.
    gui.says("Works beside another system")
    gui.shot("keep")
    # btrfs starts with systemd-boot, which can't list Windows.
    gui.choose("Filesystem", 1)
    gui.button("Continue")
    gui.says("With btrfs, the boot menu can't list the other system.")
    gui.choose("Filesystem", 0)
    gui.fill("Size of Manifest OS, in GB", "120")
    gui.expand("Swap partition")
    gui.fill("Size of the swap partition, in GB", "8")
    gui.shot("sizes")
    gui.button("Continue")
    fill_account(gui)
    gui.button("Continue")
    gui.page("Review")
    gui.says("Windows stays, and its drive gets 120 GB smaller. Manifest OS goes in that room.")
    gui.says("A menu lets you choose between Manifest OS and Windows.")
    gui.shot("review")
    gui.button("Install on Pretend NVMe (512 GB)")
    gui.page("Not installed")
    gui.says("What was on the disk is still there.")
    gui.shot("failed")
    # The same plan again would make Windows smaller twice: the disk is looked
    # at afresh, and nothing is chosen.
    install_goes("ok")
    gui.button("Try again")
    gui.page("Choose a disk")
    gui.wait_for("nothing to be chosen", lambda: not gui.usable(gui.one("button", "Continue")), 3)
    gui.disk("Pretend NVMe")
    pick(gui, "Keep Windows")
    gui.fill("Size of Manifest OS, in GB", "60")
    gui.button("Continue")
    fill_account(gui)
    gui.button("Continue")
    gui.page("Review")
    gui.button("Install on Pretend NVMe (512 GB)")
    gui.page("Installed")
    gui.shot("done")
    got = plan()
    same("where it goes", (got["disk"], got["alongside"]), ("/dev/pretend0", {"shrink": "/dev/pretend0p2", "gb": 120}))
    same("the layout", got["storage"], {"filesystem": "ext4", "swap_gb": 8, "settled": True})
    same("the second try", plan(2)["alongside"], {"shrink": "/dev/pretend0p2", "gb": 60})
    accepted()
    log = Path("/out/dry-run.log").read_text()
    for text in "would make /dev/pretend0p2 120 GB smaller", "the boot menu lists Windows too", "keeps local time":
        if text not in log:
            raise Failed(f"the dry run doesn't say “{text}”")


def offline(gui):
    Path("/tmp/offline").touch()
    gui.button("Install Manifest OS")
    gui.page("Connect to the internet")
    gui.says("Plug in an Ethernet cable")
    gui.shot("offline")
    gui.button("Try again")
    gui.says("Still no connection.")
    Path("/tmp/offline").unlink()
    gui.button("Try again")
    gui.page("Choose a setup")


def wifi(gui):
    """The network this computer is on goes along, unless it's not wanted."""
    install_goes("ok")
    Path("/tmp/on-wifi").write_text("Home & Garden")
    Path("/var/lib/iwd").mkdir(parents=True)
    Path("/var/lib/iwd/=486f6d6520262047617264656e.psk").write_text("[Security]\nPassphrase=correct\\\\horse\n")
    to_review_every_question(gui)
    offline = "will be offline"
    gui.says("Join Home & Garden by itself")
    gui.button("The manifest that will be installed")
    time.sleep(0.5)
    gui.shot("review")
    shown = gui.everything_said()
    if '"ssid": "Home & Garden"' not in shown or "horse" in shown:
        raise Failed("the manifest on the review page doesn't have the network, or shows its password")
    if offline in shown:
        raise Failed("the review says it will be offline, with a network to join")
    gui.switch("Join Home & Garden by itself")
    gui.says(offline)
    gui.shot("without")
    if '"ssid"' in gui.everything_said():
        raise Failed("the manifest still has the network")
    gui.switch("Join Home & Garden by itself")
    gui.wait_for("the network to be back", lambda: '"ssid"' in gui.everything_said())
    gui.erase()
    gui.page("Installed")
    if "keep_wifi" in plan():
        raise Failed("the plan says something about Wi-Fi that nobody chose")
    accepted()
    if "joins the Wi-Fi network Home & Garden by itself" not in Path("/out/dry-run.log").read_text():
        raise Failed("provision doesn't pass the network on")
    if "horse" in Path("/out/dry-run.log").read_text():
        raise Failed("provision shows the password")


def failures(gui):
    """An install that fails says whether the disk was touched, and can be
    tried again."""
    install_goes("refused")
    to_review_every_question(gui)
    gui.erase()
    gui.page("Not installed")
    gui.says("It went wrong on purpose")
    gui.says("Nothing on the disk was changed.")
    gui.shot("before-the-disk")
    install_goes("breaks")
    gui.button("Try again")
    gui.page("Review")
    gui.erase()
    gui.page("Not installed")
    gui.says("The disk may be partly written.")
    gui.shot("after-the-disk")
    install_goes("ok")
    gui.button("Try again")
    gui.page("Review")
    gui.erase()
    gui.page("Installed")
    same("the plan of the third try", plan(3), plan(1))
    if "systemctl reboot" in asked_for():
        raise Failed("it restarted without being asked")


def asks(gui):
    """An answer decides how the disk starts out, the person can change it, and
    the manifest says what it became."""
    install_goes("ok")
    gui.button("Install Manifest OS")
    gui.page("Choose a setup")
    gui.click("list item", "For Work")
    base(gui)
    gui.page("Questions")
    gui.switch("Will it have work files on it?")
    gui.button("Continue")
    gui.page("Choose a disk")
    gui.says("This setup asks for XFS, encryption and a 4 GB swap partition. You can change it.")
    gui.disk("Pretend SSD")
    gui.says("Fast with large files.")
    gui.button("Continue")
    gui.says("Choose a passphrase for the disk.")
    gui.shot("asked")
    gui.fill("Passphrase", "long enough")
    gui.fill("Confirm passphrase", "long enough")
    gui.switch("Swap partition")
    gui.button("Continue")
    fill_account(gui)
    gui.button("Continue")
    gui.page("Review")
    gui.says("XFS · encrypted")
    gui.button("The manifest that will be installed")
    time.sleep(0.5)
    gui.shot("review-manifest")
    if '"encrypted": true' not in gui.everything_said():
        raise Failed("the manifest on the review page doesn't say the disk is encrypted")
    gui.erase()
    gui.page("Installed")
    got = plan()
    same("the disk", got["storage"], {"filesystem": "xfs", "passphrase": "long enough", "settled": True})
    accepted()


def to_review_every_question(gui):
    gui.button("Install Manifest OS")
    gui.page("Choose a setup")
    gui.click("list item", "Every Question")
    base(gui)
    gui.page("Questions")
    gui.fill("Nickname", "ada")
    gui.button("Continue")
    gui.page("Choose a disk")
    gui.disk("Pretend SSD")
    gui.button("Continue")
    fill_account(gui)
    gui.button("Continue")
    gui.page("Review")


def no_disk(gui):
    Path("/tmp/no-disks").touch()
    gui.button("Install Manifest OS")
    gui.page("Choose a setup")
    gui.click("list item", "Every Question")
    base(gui)
    gui.page("Questions")
    gui.fill("Nickname", "ada")
    gui.button("Continue")
    gui.page("Choose a disk")
    gui.says("No disks found")
    if gui.usable(gui.one("button", "Continue")):
        raise Failed("Continue works with no disk")
    gui.shot("none")
    Path("/tmp/no-disks").unlink()
    gui.button("Look for disks again")
    gui.disk("Pretend SSD")
    gui.button("Continue")
    gui.page("Your account")


def setup(gui, stem):
    """A bundled setup, with every answer as it comes."""
    install_goes("ok")
    file = Path(f"/tmp/setups/{stem}.json")
    title = json.loads(file.read_text())["meta"]["name"]
    to_review(gui, title)
    gui.shot("review")
    if "will be offline" in gui.everything_said():
        raise Failed("the review warns that a desktop will be offline")
    gui.erase()
    gui.page("Installed")
    got = plan()
    same("the manifest", got["manifest"], str(file))
    # Nobody chose a filesystem, and this one starts with UEFI. The tests on a
    # BIOS computer get ext4.
    same("the disk", (got["disk"], got["storage"]), ("/dev/pretend1", {"filesystem": "btrfs", "settled": True}))
    accepted()


def asked():
    log = Path("/out/asked.jsonl")
    return [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []


def snapshots(app):
    """System Snapshots: save one, look at going back, do it, and the versions."""
    app.says("Sway, 47 apps, with Alpine and Debian")
    app.says("2 changes since the last snapshot")
    app.says("The last setup didn't finish")
    app.says("Didn't finish, 20 December 2026, 09:30")
    app.says("2 things not in your setup")
    app.says("Saved automatically, 12 December 2026, 09:30")
    app.shot("snapshots")
    app.button("Save Snapshot…")
    app.field("Name (optional)")
    time.sleep(0.3)
    app.input.type("typed right away")  # it has the focus
    app.fill("Name (optional)", "--dry-run it's mine")
    app.shot("name")
    app.button("Save")
    app.says("No changes since the last snapshot")
    app.says("--dry-run it's mine")
    same("asked for", asked(), [["snapshot", "--", "--dry-run it's mine"]])
    app.shot("saved")

    old = 'Go back to Before <the> & new "desktop", 3 December 2026, 09:30'
    app.button(old)
    for text in ("Go Back to “Before <the> & new \"desktop\"”?", "It needs the internet", "Comes back", "firefox",
                 "Desktop: sway → gnome", "Is switched off", "Services: sshd", "Stays, but is no longer part of the setup", "htop"):
        app.says(text)
    app.shot("preview")
    app.button("Cancel")
    time.sleep(0.5)
    same("asked for after Cancel", len(asked()), 1)
    app.button(old)
    app.button("Go Back")
    app.says("Writing files", 30)
    app.shot("going-back")
    Path("/tmp/seen").touch()
    app.says("Went back to it, 23 December 2026, 12:00")
    if "didn't finish" in app.everything_said():
        raise Failed("it still says the setup didn't finish")
    same("asked for", asked()[1:], [["rollback", f"{3:040x}"]])

    app.click("page tab", "Updates")
    app.says("Earlier Versions")
    app.says("19 packages updated")
    app.says("19 December 2026, 09:30: linux 7.3.18→7.3.19")
    app.shot("updates")
    app.switch("Hold current versions")
    app.button("Go back to the versions of 19 December 2026, 09:30")
    app.says("Apps installed since then stay.")
    Path("/tmp/engine").write_text("pinned")
    app.button("Go Back")
    app.wait_for("the versions to be asked for", lambda: len(asked()) == 4)
    same("asked for", asked()[2:], [["pin-versions", "on"], ["restore-versions", f"{19:040x}"]])
    app.says("Arch's packages are those of 19 December 2026")
    app.says("Always the newest: firefox.")
    if "Hold current versions" in app.everything_said():
        raise Failed("versions can be held on a system that's kept at a day")
    app.shot("pinned")


def snapshots_follow(app):
    """System Snapshots: a setup that's on GitHub."""
    app.click("page tab", "Updates")
    app.says("github.com/ada/setup")
    app.says("There's a newer version, with 2 changes")
    app.shot("news")
    app.button("Install…")
    app.says("Install the New Version?")
    app.says("+ Apps: krita")
    app.shot("preview")
    app.button("Install")
    app.says("Nothing new the last time it was looked at", 30)
    app.switch("Install changes by themselves")
    app.button("Check Now")
    app.wait_for("the check to be asked for", lambda: len(asked()) == 3)
    same("asked for", asked(), [["pull"], ["follow", "--updates", "auto"], ["pull", "--check"]])
    app.wait_for("the page to be back", lambda: "Check Now" in app.everything_said() or app.all("button", "Check Now"))
    app.shot("done")


def points(app):
    """System Snapshots: the whole system as it was."""
    app.click("page tab", "Restore Points")
    app.says("Made before every update")
    app.says("The newest 5 are kept.")
    app.says("Before updating")
    app.says("18 December 2026, 09:30")
    app.shot("points")
    app.button("Make One Now")
    app.says("23 December 2026, 12:00", 30)
    app.button("Go back to Before updating, 18 December 2026, 09:30")
    for text in "Go Back to This Restore Point?", "when the computer next starts", "Data in /var", "Your home folder, and other drives":
        app.says(text)
    app.shot("question")
    app.button("Cancel")
    time.sleep(0.5)
    same("asked for after Cancel", len(asked()), 1)
    app.button("Go back to Before updating, 18 December 2026, 09:30")
    app.button("Go Back")
    app.says("Going back at the next start", 30)
    app.shot("picked")
    app.button("Restart…")
    app.says("Save your work first")
    app.button("Cancel")
    time.sleep(0.5)
    app.button("Stay Here")
    app.wait_for("it to stay", lambda: "Going back at the next start" not in app.everything_said(), 30)
    app.button("Delete Until you went back, 20 December 2026, 09:30")
    app.says("is only there")
    app.shot("delete")
    app.button("Delete")
    app.wait_for("it to go", lambda: "Until you went back" not in app.everything_said(), 30)
    old = "2026-12-18-093000"
    same("asked for", [a[1:] for a in asked()], [["make"], ["use", old], ["stay"], ["delete", "2026-12-20-093000-left"]])
    app.shot("deleted")


def answers(app):
    """System Snapshots: changing the answers to the setup's questions."""
    app.click("page tab", "Answers")
    app.says("Your Answers")
    app.says("For the shop. It isn't saved")
    same("the launcher is asked", "Game launcher" in app.everything_said(), False)
    app.shot("answers")
    app.switch("Games")
    app.button("Review Changes…")
    app.says("this one is required")
    app.shot("required")
    app.button("Undo Changes")
    app.wait_for("the bar to go", lambda: not app.all("button", "Review Changes…"))
    app.choose("Favourite colour", 2)
    app.shot("changed")
    app.button("Review Changes…")
    for text in "Change Your Setup?", "Favourite colour: green → blue", "Your answers are saved. To change", "/etc/shop.conf":
        app.says(text)
    app.shot("only-saved")
    app.button("Cancel")
    time.sleep(0.5)
    app.switch("Games")
    app.fill("Game launcher", "steam")
    app.switch("music")
    app.fill("Access token", "very secret")
    app.button("Review Changes…")
    for text in "Extras: music → nothing", "Games: no → yes", "Game launcher: nothing → steam", "Access token: a new one", "Is added", "It needs the internet":
        app.says(text)
    if "very secret" in app.everything_said() or "/etc/shop.conf" in app.everything_said():
        raise Failed("it shows the secret, or says it's missing")
    app.shot("review")
    app.button("Change")
    app.wait_for("the change to be asked for", lambda: len(asked()) == 1, 30)
    app.wait_for("the bar to go", lambda: not app.all("button", "Review Changes…"), 30)
    new = {"shade": "blue", "extras": [], "gaming": True, "launcher": "steam", "token": "very secret"}
    same("asked for", asked(), [["answers", "--from", new]])
    if "very secret" in Path("/out/previewed.jsonl").read_text():
        raise Failed("the secret was given as an argument")
    same("the token is still there", app.typed(app.field("Access token")), "")
    same("the launcher", app.typed(app.field("Game launcher")), "steam")
    app.shot("done")
    app.click("page tab", "Snapshots")
    app.says("Answers changed, 23 December 2026, 12:00")


def snapshots_wrong(app):
    """System Snapshots, when things go wrong."""
    app.says("reading the recorded manifest: it's broken")
    app.shot("unreadable")
    Path("/tmp/engine").write_text("closed")
    app.button("Try Again")
    app.button("Save Snapshot…")
    app.button("Save")
    app.wait_for("the save to be asked for", lambda: asked() == [["snapshot"]])
    app.says("2 changes since the last snapshot")
    Path("/tmp/engine").write_text("breaks")
    app.button("Save Snapshot…")
    app.button("Save")
    app.says("That didn't work: the network went away on purpose")
    app.shot("breaks")
    app.button("Dismiss")
    Path("/tmp/engine").write_text("closed")
    app.click("page tab", "Updates")
    app.switch("Hold current versions", stays=True)
    same("asked for", asked()[2:], [["pin-versions", "on"]])
    app.shot("closed")


def main(name):
    # Everything the installer reads: the bundled setups, and one that asks
    # one of every question.
    shutil.copytree("/bundled", "/tmp/setups", ignore=lambda d, names: [n for n in names if not n.endswith(".json")])
    Path("/tmp/setups/every-question.json").write_text(json.dumps(QUESTIONS))
    Path("/tmp/setups/for-work.json").write_text(json.dumps(WORK))
    settings = Path("/tmp/.config/gtk-4.0/settings.ini")
    settings.parent.mkdir(parents=True)
    settings.write_text("[Settings]\ngtk-enable-animations=false\n")
    # The accessibility bus, before the installer looks for it.
    Atspi.get_desktop(0).get_child_count()
    env = {**os.environ, "MANIFEST_OS_EXAMPLES": "/tmp/setups", "WLR_BACKENDS": "headless", "WLR_LIBINPUT_NO_DEVICES": "1",
           "WLR_RENDERER": "pixman", "GDK_BACKEND": "wayland", "GSK_RENDERER": "cairo", "GDK_DEBUG": "no-portals",
           "GIO_USE_VFS": "local", "TZ": "UTC", "LD_LIBRARY_PATH": "/tools/usr/lib"}
    program = "manifest-snapshots" if name.startswith(("snapshots", "answers", "points")) else "manifest-gui"
    Path("/tmp/engine").write_text({"snapshots-wrong": "unreadable", "snapshots-follow": "follows"}.get(name, "ok"))
    with open("/out/installer.log", "w") as log:
        cage = subprocess.Popen(["cage", "--", f"/built/{program}"], env=env, stdout=log, stderr=log)
    os.environ["WAYLAND_DISPLAY"] = "wayland-0"
    gui = None
    try:
        gui = Program("/out", program)
        if name.startswith("setup:"):
            setup(gui, name.removeprefix("setup:"))
        else:
            {"everything": everything, "mistakes": mistakes, "offline": offline, "wifi": wifi, "failures": failures, "no-disk": no_disk, "beside": beside, "asks": asks, "elsewhere": elsewhere, "bases": bases, "snapshots-follow": snapshots_follow,
             "answers": answers, "points": points, "snapshots": snapshots, "snapshots-wrong": snapshots_wrong}[name](gui)
        if cage.poll() is not None:
            raise Failed(f"{program} closed by itself")
        said = "ok"
    except Exception as e:
        traceback.print_exc()
        said = str(e) or repr(e)
        if gui:
            try:
                gui.shot("FAILED")
                gui.dump()
            except Exception:
                traceback.print_exc()
    Path("/out/result.txt").write_text(said + "\n")
    cage.kill()


main(sys.argv[1])
