"""An AudioStrada started for the suite, seen through its probe and used with the real mouse and
keyboard."""

import json
import os
import pathlib
import re
import shutil
import socket
import struct
import subprocess
import sys
import threading
import time
import zlib

if sys.platform == "win32":
    from . import windows as system
elif sys.platform == "darwin":
    from . import macos as system
else:
    from . import linux as system

COMMAND = system.COMMAND
ROOT = pathlib.Path(__file__).resolve().parents[3]
# The plugin built for the tests, a gain with a window of its own.
TEST_PLUGIN = "clap:com.audiostrada.test-gain"
LIBRARY = {"win32": "audiostrada_test_plugin.dll", "darwin": "libaudiostrada_test_plugin.dylib"}.get(
    sys.platform, "libaudiostrada_test_plugin.so")
MENU = "AudioStrada menu"


class Failed(AssertionError):
    """What the scenario expects is not there."""


class Skipped(Exception):
    """This computer has not what the scenario needs."""


class UserIsHere(Exception):
    """Someone took the mouse: the scenario is played again once they are done."""


class Thing:
    """A control or a text on the screen."""

    def __init__(self, window, area, name, control=None):
        self.window, self.area, self.name = window, area, name
        self.control = control or {}

    def __repr__(self):
        return f"<{self.role} {self.name!r} in {self.window['title']!r}>"

    @property
    def role(self):
        return self.control.get("role", "Text")

    @property
    def on(self):
        return self.control.get("on")

    @property
    def value(self):
        return self.control.get("number", self.control.get("value"))

    @property
    def enabled(self):
        return not self.control.get("disabled")

    @property
    def center(self):
        return self.at(0.5, 0.5)

    def at(self, across, down):
        """A place in it: 0 to 1 from its left and its top."""
        left, top, right, bottom = self.area
        return left + (right - left) * across, top + (bottom - top) * down


class Screen:
    """What every window shows at one moment."""

    def __init__(self, seen):
        # Menus are above everything, then the window in use, the main one last.
        self.windows = sorted(
            seen["windows"],
            key=lambda w: (not w["title"].startswith(MENU), not w["focused"], w["main"]))

    def window(self, title):
        """The window whose title has `title`; "" is the main one."""
        for w in self.windows:
            if w["main"] if title == "" else title in w["title"]:
                return w
        return None

    def menus(self):
        return [w for w in self.windows if w["title"].startswith(MENU)]

    def _in(self, title):
        if title is None:
            return self.windows
        w = self.window(title)
        return [w] if w else []

    def controls(self, name=None, role=None, window=None, within=None):
        """The controls called `name` (see `matches`)."""
        for w in self._in(window):
            for c in reversed(w["controls"]):
                known = c.get("name") or c.get("value") or ""
                if role and c["role"] != role or not matches(known, name):
                    continue
                if within and not inside(c["area"], within):
                    continue
                yield Thing(w, c["area"], known, c)

    def texts(self, text=None, window=None, within=None):
        for w in self._in(window):
            for t, area in reversed(w["texts"]):
                if matches(t, text) and (not within or inside(area, within)):
                    yield Thing(w, area, t)

    def find(self, name, role=None, window=None, within=None):
        """The frontmost control of that name, else the frontmost text."""
        found = next(self.controls(name, role, window, within), None)
        if not found and not role:
            found = next(self.texts(name, window, within), None)
        return found


def matches(known, wanted):
    """A text is known whole. A control without one is named by its tooltip, of which the first
    words are enough: "Record arm", "Zoom in", "Automation"."""
    if wanted is None:
        return True
    if isinstance(wanted, re.Pattern):
        return bool(wanted.search(known))
    known, wanted = known.strip(), wanted.strip().rstrip("…")
    after = known[len(wanted):]
    return known.startswith(wanted) and (not after.strip("…") or after.lstrip()[0] in "\n(.:"
                                         or after[0] == "\n")


def inside(area, box):
    x, y = (area[0] + area[2]) / 2, (area[1] + area[3]) / 2
    return box[0] <= x <= box[2] and box[1] <= y <= box[3]


class App:
    def __init__(self, exe, folder, project=None, port=47855, preferences=None, keep=None,
                 plugin=False):
        """Starts AudioStrada on a profile of its own in `folder`, kept from `keep` if given.
        `preferences` changes some of its interface settings. With `plugin`, it knows one
        plugin, the repository's own (`TEST_PLUGIN`), and none of those installed."""
        self.folder = pathlib.Path(folder)
        self.profile = pathlib.Path(keep) if keep else self.folder / "profile"
        self.port, self.last, self.home = port, None, system.cursor()
        self.link, self.reader, self.closed = None, None, False
        settings = self.profile / "config" / "audiostrada"
        if not keep:
            settings.mkdir(parents=True, exist_ok=True)
            chosen = {**INTERFACE, "disable_plugins": not plugin, **(preferences or {})}
            lines = [f"{name} = {json.dumps(value)}" for name, value in chosen.items()]
            (settings / "preferences.toml").write_text(
                PREFERENCES + "\n".join(lines) + "\n", "utf-8")
            # Every file dialog opens in the scenario's own folder.
            files = self.folder / "files"
            files.mkdir(exist_ok=True)
            kinds = ("project", "other-project", "archive", "audio", "midi", "export",
                     "effect-file", "impulse", "nam")
            (settings / "folders.json").write_text(
                json.dumps({kind: str(files) for kind in kinds}), "utf-8")
            if plugin:
                self._know_plugin(exe)
        self.files = self.folder / "files"
        self.token = settings / "control-token"
        self.token.unlink(missing_ok=True)
        self.log = self.folder / "audiostrada.log"
        command = [str(exe), "--profile", str(self.profile), "--control", str(port)]
        if project:
            command.append(str(project))
        environment = dict(os.environ, AUDIOSTRADA_PROBE="1", NO_COLOR="1")
        self.started = time.perf_counter()
        with open(self.log, "ab") as log:
            self.process = subprocess.Popen(
                command, stdout=log, stderr=log, stdin=subprocess.DEVNULL, env=environment,
                cwd=self.folder)
        self.pids = {self.process.pid}
        try:
            self._connect()
            self.wait(lambda: self.look().window(""), 60, "the main window")
            self.opened = time.perf_counter() - self.started
            self.front()
        except BaseException:
            self.close()
            raise

    def _know_plugin(self, exe):
        """Writes the list of plugins a scan of the test plugin gives, with those every
        computer of this system has (`PLUGINS`)."""
        built = [ROOT / "target" / profile / deps / LIBRARY
                 for profile in ("release", "debug") for deps in ("", "deps")]
        built = [path for path in built if path.exists()]
        if not built:
            raise Skipped("the test plugin is not built: "
                          "scripts/build.sh --release -p audiostrada-test-plugin")
        path = self.folder / "plugins" / "test-gain.clap"
        path.parent.mkdir(exist_ok=True)
        shutil.copy(max(built, key=lambda p: p.stat().st_mtime), path)
        files = {}
        for form, path in [("Clap", path), *getattr(system, "PLUGINS", ())]:
            path = pathlib.Path(path)
            found = subprocess.run([str(exe), "plugin-scan", form.lower(), str(path)], timeout=60,
                                   capture_output=True, encoding="utf-8", cwd=self.folder)
            check(found.returncode == 0, f"{path.name} is not a plugin: {found.stderr}")
            files[str(path)] = {"format": form, "modified": int(path.stat().st_mtime),
                                "result": {"Ok": json.loads(found.stdout)}}
        cache = self.profile / "cache" / "audiostrada"
        cache.mkdir(parents=True, exist_ok=True)
        (cache / "plugins.json").write_text(
            json.dumps({"version": 1, "files": files}), "utf-8")

    # The control channel.

    def _connect(self, wait=60):
        end = time.perf_counter() + wait
        while time.perf_counter() < end:
            self.alive()
            try:
                token = self.token.read_text("utf-8").strip()
                self.link = socket.create_connection(("127.0.0.1", self.port), 5)
                self.link.settimeout(620)
                self.reader = self.link.makefile("r", encoding="utf-8")
                self.secret = token
                return
            except (OSError, ValueError):
                time.sleep(0.05)
        raise Failed("AudioStrada does not listen")

    def alive(self):
        code = self.process.poll()
        if code is not None:
            raise Failed(f"AudioStrada ended with code {code}: {self.end_of_log()}")

    def end_of_log(self, lines=3):
        text = self.log.read_text("utf-8", "replace") if self.log.exists() else ""
        return "\n".join(text.splitlines()[-lines:])

    def complaints(self):
        """What the log says went wrong, each once: errors, pictures lost."""
        text = self.log.read_text("utf-8", "replace") if self.log.exists() else ""
        text = re.sub(r"\x1b\[[0-9;]*m", "", text)
        found = re.findall(r"(?m)^.*(?: ERROR |panicked at|Missing texture).*$", text)
        return list(dict.fromkeys(re.sub(r"^\S+Z|\d+|\s+", " ", line).strip() for line in found))

    def call(self, tool, **arguments):
        """A tool of the control channel, as an assistant calls it."""
        request = {"token": self.secret, "tool": tool, "arguments": arguments}
        try:
            self.link.sendall((json.dumps(request) + "\n").encode())
            line = self.reader.readline()
        except OSError:
            line = ""
        if not line:
            time.sleep(0.3)
            self.alive()
            raise Failed(f"no answer to {tool}: {self.end_of_log()}")
        answer = json.loads(line)
        if "error" in answer:
            raise Failed(f"{tool}: {answer['error']}")
        return answer["ok"]

    def project(self):
        return self.call("inspect_project", detail="full")

    def track(self, name):
        tracks = [t for t in self.project()["tracks"] if t["name"] == name]
        check(tracks, f"no track {name!r}")
        return tracks[0]

    def clips(self, track):
        return sorted(self.track(track)["clips"], key=lambda c: c["start"])

    def spot(self, canvas, **where):
        """A place of a canvas: `app.spot("timeline", track="Bass", at=2.5, height=0.5)`."""
        return tuple(self.call("ui_spot", canvas=canvas, **where))

    def action(self, name):
        """A command by its name, where the menus are not what is tested."""
        self.call("run_action", name=name)

    # The eyes.

    def look(self):
        return Screen(self.call("ui_look"))

    def wait(self, condition, seconds=5, what="what was expected"):
        """The first true value of `condition`."""
        end = time.perf_counter() + seconds
        while True:
            self.alive()
            value = condition()
            if value:
                return value
            if time.perf_counter() > end:
                raise Failed(f"{what}: not there after {seconds} s")
            time.sleep(0.03)

    def expect(self, value, wanted, what, seconds=4, close=None):
        """Waits for `value()` to be `wanted` (within `close` for a number)."""
        end = time.perf_counter() + seconds
        while True:
            now = value()
            if near(now, wanted, close):
                return now
            if time.perf_counter() > end:
                raise Failed(f"{what}: {now!r} instead of {wanted!r}")
            time.sleep(0.03)

    def steady(self, value, seconds=5, passes=0.25):
        """`value()` once it no longer changes: a view that glides, a file being written."""
        end, before, since = time.perf_counter() + seconds, None, 0
        while time.perf_counter() < end:
            now = value()
            if now != before:
                before, since = now, time.perf_counter()
            elif time.perf_counter() - since >= passes:
                break
            time.sleep(0.03)
        return before

    def find(self, name, role=None, window=None, within=None, seconds=5):
        screen = None

        def there():
            nonlocal screen
            screen = self.look()
            return screen.find(name, role, window, within)

        try:
            return self.wait(there, seconds)
        except Failed:
            self.alive()
            shown = {w["title"]: " | ".join(dict.fromkeys(
                         t for t, _ in reversed(w["texts"]) if 1 < len(t) < 40))[:400]
                     for w in screen._in(window)[:2]}
            wanted = getattr(name, "pattern", name)
            raise Failed(f"{wanted!r} is not on the screen, which shows {shown}") from None

    def shows(self, name, window=None):
        return self.look().find(name, window=window) is not None

    def gone(self, name, window=None, seconds=4):
        self.wait(lambda: not self.shows(name, window), seconds, f"{name!r} to go")

    def still(self, seconds=5, passes=0.25):
        """Waits for the windows to stop moving things."""
        def shape():
            return [(w["title"], w["area"], len(w["texts"])) for w in self.look().windows]

        end, before, since = time.perf_counter() + seconds, None, 0
        while time.perf_counter() < end:
            now = shape()
            if now != before:
                before, since = now, time.perf_counter()
            elif time.perf_counter() - since >= passes:
                return
            time.sleep(0.03)

    # The hands.

    def _guard(self):
        """Stops when someone else moves the mouse."""
        here = system.cursor()
        if self.last and max(abs(a - b) for a, b in zip(here, self.last)) > 3:
            x, y = self.last
            # The edge of a screen stopped it, not a hand.
            check(any(a <= x < c and b <= y < d for a, b, c, d in system.screens()),
                  f"{x}, {y} is out of the screens: {system.screens()}")
            raise UserIsHere(f"the mouse is at {here}, it was left at {self.last}")

    def _ours(self, window):
        if system.pid_of(window) not in self.pids:
            self.pids = system.family(self.process.pid)
        return system.pid_of(window) in self.pids

    def _under(self):
        """Presses nothing of another application."""
        x, y = system.cursor()
        window = system.at(x, y)
        if not window or not self._ours(window):
            name = system.title(window) if window else None
            raise Failed(f"another application's window is at {x}, {y}: {name!r}")
        return window

    @staticmethod
    def _place(target):
        return target.center if isinstance(target, Thing) else target

    def move(self, target, seconds=0.1):
        self._guard()
        x, y = self._place(target)
        a, b = self.last or system.cursor()
        if abs(a - x) < 2 and abs(b - y) < 2:
            # A hand never clicks twice without moving at all, which a window reached again when
            # the one above it closed does not hear about.
            a, b = a + 4, b + 3
        steps = max(3, int(seconds / 0.008))
        for n in range(1, steps + 1):
            self._guard()
            place = round(a + (x - a) * n / steps), round(b + (y - b) * n / steps)
            system.move(*place)
            self.last = place
            time.sleep(seconds / steps)

    def _hold(self, keys):
        """"Ctrl" is the command key, as in the manual."""
        for k in keys:
            system.key(COMMAND if k == "Ctrl" else k, True)

    def _release(self, keys):
        for k in reversed(keys):
            system.key(COMMAND if k == "Ctrl" else k, False)

    def click(self, target, holding=(), which="left", times=1, **where):
        """Clicks a thing, a place, or what has this name on the screen."""
        if isinstance(target, (str, re.Pattern)):
            target = self.find(target, **where)
        self.move(target)
        self._under()
        self._hold(holding)
        try:
            for _ in range(times):
                system.button(which, True)
                time.sleep(0.04)
                system.button(which, False)
                time.sleep(0.05)
        finally:
            self._release(holding)
        time.sleep(0.05)
        return target

    def double_click(self, target, **where):
        time.sleep(0.4)
        return self.click(target, times=2, **where)

    def right_click(self, target, **where):
        return self.click(target, which="right", **where)

    def drag(self, start, end, holding=(), seconds=0.35, which="left"):
        """A drag, `end` being a place or how far to go when `start` is a thing."""
        self.move(start)
        self._under()
        self._hold(holding)
        try:
            system.button(which, True)
            time.sleep(0.08)
            try:
                self.move(end, seconds)
                time.sleep(0.08)
            finally:
                system.button(which, False)
        finally:
            self._release(holding)
        time.sleep(0.08)

    def wheel(self, target, notches, holding=()):
        self.move(target)
        self._under()
        self._hold(holding)
        try:
            for _ in range(abs(int(notches))):
                system.wheel(1 if notches > 0 else -1)
                time.sleep(0.02)
        finally:
            self._release(holding)

    def key(self, keys):
        """A shortcut as the manual writes it: "Ctrl+Shift+D" ("Ctrl" is the command key)."""
        window = system.front()
        if not window or not self._ours(window):
            name = system.title(window) if window else None
            raise Failed(f"the keyboard goes to another application: {name!r}")
        *held, last = keys.split("+") if keys != "+" else ["+"]
        # As the manual says too, some stay on the Control key on macOS.
        if last in getattr(system, "CONTROL", ()):
            held = ["Control" if k == "Ctrl" else k for k in held]
        self._hold(held)
        try:
            system.key(last, True)
            time.sleep(0.03)
            system.key(last, False)
        finally:
            self._release(held)
        time.sleep(0.06)

    @staticmethod
    def label(keys):
        """A shortcut as the interface shows it: "Shift+F9", or "⇧F9" on macOS."""
        signs = getattr(system, "SIGNS", None)
        return "".join(signs.get(k, k) for k in keys.split("+")) if signs else keys

    def write(self, text):
        window = system.front()
        check(window and self._ours(window), "the keyboard goes to another application")
        system.write(text)

    def menu(self, *path):
        """Opens a menu and its submenus and clicks the last: `app.menu("Help", "About…")`."""
        self.click(path[0], window="")
        for step in path[1:]:
            self.choose(step)

    def choose(self, item):
        """Clicks an item of the menu open."""
        def there():
            seen = self.look()
            # In the menu's own window: the one it belongs to shows the same texts before it opens.
            return next((t for m in seen.menus() for t in seen.texts(item, m["title"])), None)

        found = self.wait(there, 4, f"{item!r} in a menu")
        # Along the item that opened a submenu, or the pointer would cross the others.
        self.move((found.center[0], self.last[1]), 0.06)
        self.click(found)

    # The windows.

    def windows(self):
        self.pids = system.family(self.process.pid)
        return system.windows(self.pids)

    def native(self, title):
        """The system's window whose title has `title`; "" is the main one."""
        for window in self.windows():
            name = system.title(window)
            if (name.endswith("— AudioStrada") and name.count("—") == 1 and ":" not in name
                    if title == "" else title in name):
                return window
        return None

    def front(self, title=None):
        """Brings a window to the front: the main one unless it has a title."""
        name = self.look().window("")["title"] if title is None else title
        window = self.wait(lambda: self.named(name), 5, f"the window {name!r}")
        check(system.activate(window), f"{name!r} does not come to the front")
        time.sleep(0.1)
        return window

    def settled(self, title, seconds=4):
        """The window just opened, once it has the keyboard and has found its place."""
        def there():
            window = self.named(title)
            return window if window and system.front() == window else None

        window = self.wait(there, seconds, f"the window {title!r} opened in front")
        self.still()
        return window

    def named(self, title):
        for window in self.windows():
            if title and title in system.title(window) or not title and self.is_main(window):
                return window
        return None

    def is_main(self, window):
        """The main window is where the probe says the main content is."""
        seen = self.look().window("")["area"]
        box = system.area(window)
        return (box[0] - 2 <= seen[0] and box[1] - 2 <= seen[1]
                and box[2] + 2 >= seen[2] and box[3] + 2 >= seen[3]
                and not system.title(window).startswith(MENU))

    def dialog(self, seconds=6):
        """The system's file dialog, once it is on the screen."""
        found = self.wait(
            lambda: next((d for d in self.windows() if system.is_dialog(d)), None),
            seconds, "a file dialog")
        time.sleep(0.6)
        return found

    def answer_dialog(self, name):
        """Gives the file dialog a file of the scenario's folder, and nothing else."""
        path = pathlib.Path(name)
        path = path if path.is_absolute() else self.files / path
        check(self.folder in path.parents, f"{path} is outside the scenario's folder")
        dialog = self.dialog()
        system.answer_dialog(dialog, str(path))
        self.wait(lambda: dialog not in self.windows(), 6, "the file dialog to close")

    # The order of the windows.

    def above(self, upper, lower):
        """The window titled `upper` is over the one titled `lower`, "" being the main one."""
        windows = self.windows()
        upper, lower = (self.named(title) for title in (upper, lower))
        return upper in windows and lower in windows and (
            windows.index(upper) < windows.index(lower))

    def seen(self, thing):
        """Nothing covers the middle of a thing: the window there is its own."""
        window = system.at(*thing.center)
        if thing.window["main"]:
            return self.is_main(window)
        return system.title(window) == thing.window["title"]

    # Figures.

    def usage(self):
        return system.usage(self.process.pid)

    def cpu(self, seconds=3):
        """The share of one core used meanwhile, the plugins' processes left out."""
        before, at = self.usage()["cpu"], time.perf_counter()
        time.sleep(seconds)
        return (self.usage()["cpu"] - before) / (time.perf_counter() - at)

    def freezes(self):
        return Freezes(self)

    def picture(self, path, window):
        png(path, *system.grab(window["area"]))

    def pictures(self, folder):
        """Every window as it is on the screen, the frontmost first."""
        for window in self.windows():
            if system.is_dialog(window):
                # It keeps the application from answering on macOS.
                system.close(window)
                self.wait(lambda: window not in self.windows(), 3, "the file dialog closed")
        for n, window in enumerate(self.look().windows, 1):
            self.picture(pathlib.Path(folder) / f"window {n}.png", window)

    def colors(self, box):
        """The shares of a part of the screen that are vividly red, green and blue."""
        width, height, rgb = system.grab(box)
        counts = [0, 0, 0]
        for n in range(0, len(rgb), 3):
            pixel = rgb[n:n + 3]
            if max(pixel) - min(pixel) > 100:
                counts[pixel.index(max(pixel))] += 1
        return [c / (width * height) for c in counts]

    def close(self):
        """Ends the application without asking it, and gives the mouse back."""
        self.closed = True
        if self.link:
            self.link.close()
        if self.process.poll() is None:
            # On Linux it is another program's, and would stay.
            for window in self.windows():
                if system.is_dialog(window):
                    system.close(window)
            for pid in system.family(self.process.pid) - {self.process.pid}:
                try:
                    os.kill(pid, 9)
                except OSError:
                    pass
            self.process.kill()
            self.process.wait(10)
        if self.last and max(abs(a - b) for a, b in zip(system.cursor(), self.last)) <= 3:
            system.move(*self.home)


class Freezes:
    """The longest time the interface took to answer while something was done."""

    def __init__(self, app):
        self.app, self.worst, self.all = app, 0.0, []
        self.stop = threading.Event()
        self.thread = threading.Thread(target=self._run, daemon=True)

    def _run(self):
        link = socket.create_connection(("127.0.0.1", self.app.port), 5)
        link.settimeout(120)
        reader = link.makefile("r", encoding="utf-8")
        request = {"token": self.app.secret, "tool": "ui_ping", "arguments": {}}
        line = (json.dumps(request) + "\n").encode()
        while not self.stop.is_set():
            before = time.perf_counter()
            try:
                link.sendall(line)
                if not reader.readline():
                    return
            except OSError:
                return
            took = time.perf_counter() - before
            self.all.append(took)
            self.worst = max(self.worst, took)
            time.sleep(0.01)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.stop.set()
        self.thread.join(10)


def near(now, wanted, close):
    if close is None:
        return now == wanted
    if isinstance(now, (list, tuple)):
        return len(now) == len(wanted) and all(near(a, b, close) for a, b in zip(now, wanted))
    return now is not None and abs(now - wanted) <= close


def check(condition, what):
    if not condition:
        raise Failed(what)


# No sound comes out and nothing is asked on the web.
PREFERENCES = """recent = []

[audio]
backend = "Dummy"

[ui]
"""
INTERFACE = {
    "language": "English",
    "theme": "Dark",
    "check_updates": False,
    "seen_version": "999.0.0",
    "appimage_asked": True,
}


def png(path, width, height, rgb):
    def chunk(kind, data):
        check = zlib.crc32(kind + data)
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", check)

    line = width * 3
    rows = b"".join(b"\0" + rgb[y * line:(y + 1) * line] for y in range(height))
    size = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    pathlib.Path(path).write_bytes(
        b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", size)
        + chunk(b"IDAT", zlib.compress(rows, 6)) + chunk(b"IEND", b""))


def wait_for_quiet(seconds=8, limit=1800):
    """Until nobody has touched the mouse nor the keyboard for a while."""
    end, told = time.perf_counter() + limit, False
    while system.quiet() < seconds:
        if time.perf_counter() > end:
            raise SystemExit("someone is using the computer: the suite stops here")
        if not told:
            print("  (waiting for the mouse and the keyboard to be left alone)", flush=True)
            told = True
        time.sleep(1)


def clean(folder):
    shutil.rmtree(folder, ignore_errors=True)
    pathlib.Path(folder).mkdir(parents=True, exist_ok=True)
