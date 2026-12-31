#!/usr/bin/env python3
"""Plays the acceptance scenarios on Linux in a GNOME without a screen, the mouse left alone.

  python3 scripts/uitest/headless.py                    # every scenario
  python3 scripts/uitest/headless.py --sessions 4 midi  # four sessions side by side, as run.py

Each session has two virtual screens, a home and a bus of its own. The scenarios measuring the
speed are played alone, last. See README.md beside this file for the packages needed.
"""

import argparse
import concurrent.futures
import os
import pathlib
import shutil
import signal
import subprocess
import sys
import tempfile
import time

HERE = pathlib.Path(__file__).resolve().parent
SHELL = ["gnome-shell", "--headless", "--wayland", "--wayland-display=wayland-uitest",
         "--virtual-monitor", "1920x1080", "--virtual-monitor", "1920x1080"]
# The mouse starts in the corner that opens the overview.
SETTINGS = """[org/gnome/shell]
welcome-dialog-last-shown-version='99'
[org/gnome/desktop/interface]
enable-hot-corners=false
"""


class Session:
    """A GNOME of its own, on two virtual screens."""

    def __init__(self, folder, number):
        self.folder, self.number = folder, number
        keep = {k: v for k, v in os.environ.items()
                if k not in ("DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "AT_SPI_BUS_ADDRESS",
                             "DBUS_SESSION_BUS_ADDRESS", "GNOME_SETUP_DISPLAY", "LANGUAGE")}
        self.environment = dict(
            keep, HOME=str(folder / "home"), XDG_RUNTIME_DIR=str(folder / "run"),
            **{f"XDG_{kind}_HOME": str(folder / kind.lower())
               for kind in ("CONFIG", "DATA", "CACHE", "STATE")},
            GSETTINGS_BACKEND="keyfile", XDG_CURRENT_DESKTOP="GNOME", LC_ALL="C.UTF-8",
            XDG_SESSION_TYPE="wayland", XDG_SESSION_DESKTOP="gnome")
        for name in ("home", "data", "cache", "state", "config/glib-2.0/settings"):
            (folder / name).mkdir(parents=True)
        (folder / "run").mkdir(mode=0o700)
        (folder / "config/glib-2.0/settings/keyfile").write_text(SETTINGS)
        self.log = folder / "shell.log"
        with open(self.log, "wb") as log:
            self.processes = [subprocess.Popen(
                ["dbus-run-session", "--", "sh", "-c",
                 'echo "$DBUS_SESSION_BUS_ADDRESS" > "$0" && exec "$@"', str(folder / "bus"),
                 *SHELL],
                env=self.environment, cwd=folder / "home", stdout=log, stderr=log,
                start_new_session=True)]

    def ready(self, wait=60):
        """Waits for its X server, leaves the overview, and accepts what GNOME asks."""
        end, display = time.monotonic() + wait, None
        while not display:
            text = self.log.read_text("utf-8", "replace")
            if self.processes[0].poll() is not None or time.monotonic() > end:
                raise SystemExit(f"GNOME did not start:\n{text[-3000:]}")
            display = next((line.split("X11 display ")[1].split()[0].rstrip(",")
                            for line in text.splitlines() if "public X11 display " in line), None)
            time.sleep(0.2)
        self.environment.update(
            DISPLAY=display, WAYLAND_DISPLAY="wayland-uitest",
            DBUS_SESSION_BUS_ADDRESS=(self.folder / "bus").read_text().strip(),
            XAUTHORITY=str(next((self.folder / "run").glob(".mutter-Xwaylandauth.*"))))
        self.processes.append(subprocess.Popen(
            [sys.executable, __file__, "--accept"], env=self.environment,
            start_new_session=True))
        # Asked now: its dialog would come over the first scenario, and the overview back with it.
        subprocess.run(
            [sys.executable, "-c", "from driver.app import wait_for_quiet; wait_for_quiet(1, 60)"],
            env=self.environment, cwd=HERE, stdout=subprocess.DEVNULL, check=True)
        left = 0
        while left < 5:
            if time.monotonic() > end:
                raise SystemExit("GNOME stays on its overview")
            left = left + 1 if "false" in self._overview("Get") else 0
            if not left:
                self._overview("Set", "<false>")
            time.sleep(0.3)

    def _overview(self, what, *value):
        return subprocess.run(
            ["gdbus", "call", "--session", "--dest", "org.gnome.Shell", "--object-path",
             "/org/gnome/Shell", "--method", f"org.freedesktop.DBus.Properties.{what}",
             "org.gnome.Shell", "OverviewActive", *value],
            env=self.environment, capture_output=True, text=True).stdout

    def play(self, arguments, results):
        """Plays scenarios with run.py, telling them as they go; gives its exit code."""
        command = [sys.executable, "-u", str(HERE / "run.py"), "--port", str(47855 + self.number),
                   "--results", str(results / f"session-{self.number}"), *arguments]
        run = subprocess.Popen(command, env=self.environment, stdout=subprocess.PIPE,
                               stderr=subprocess.STDOUT, encoding="utf-8", errors="replace")
        for line in run.stdout:
            if line.strip():
                print(f"{self.number}: {line}", end="", flush=True)
        return run.wait()

    def close(self):
        for process in reversed(self.processes):
            try:
                os.killpg(process.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            process.wait()
            # Its programs end after it.
            for _ in range(50):
                try:
                    os.killpg(process.pid, 0)
                except ProcessLookupError:
                    break
                time.sleep(0.1)
            else:
                os.killpg(process.pid, signal.SIGKILL)


def accept():
    """Accepts the remote interaction GNOME asks for in this session, whenever it does."""
    import gi
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi, GLib

    def inside(node):
        yield node
        for i in range(node.get_child_count()):
            child = node.get_child_at_index(i)
            if child:
                yield from inside(child)

    def press(node):
        # The row of a switch has its name and its role, and nothing to do.
        if node.get_n_actions():
            node.do_action(0)

    Atspi.init()
    while True:
        time.sleep(0.5)
        try:
            desktop = Atspi.get_desktop(0)
            apps = [desktop.get_child_at_index(i) for i in range(desktop.get_child_count())]
            for app in apps:
                if not app or "portal-gnome" not in (app.get_name() or ""):
                    continue
                nodes = list(inside(app))
                for node in nodes:
                    on = node.get_state_set().contains(Atspi.StateType.CHECKED)
                    if node.get_role_name() == "switch" and not on:
                        press(node)
                time.sleep(0.3)
                for node in nodes:
                    if node.get_role_name() == "button" and node.get_name() == "Share":
                        press(node)
        except GLib.Error:  # The dialog closed meanwhile.
            pass


def together(calls):
    """Runs them side by side; gives what they return."""
    with concurrent.futures.ThreadPoolExecutor(max(len(calls), 1)) as pool:
        return [one.result() for one in [pool.submit(call) for call in calls]]


def main():
    arguments = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    arguments.add_argument("only", nargs="*", help="words found in a file's or scenario's name")
    arguments.add_argument("--sessions", type=int, default=1, help="how many side by side")
    arguments.add_argument("--without", help="leaves out those with this in their name")
    arguments.add_argument("--app", type=pathlib.Path, help="the executable to test")
    arguments.add_argument("--once", action="store_true", help="does not play failures again")
    arguments.add_argument("--results", type=pathlib.Path, help="where the folders are kept",
                           default=pathlib.Path(tempfile.gettempdir()) / "audiostrada-uitest")
    options = arguments.parse_args()
    chosen = ["--without", options.without] if options.without else []
    common = ["--app", str(options.app.resolve())] if options.app else []
    common += ["--once"] if options.once else []
    results = options.results.resolve()

    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))  # The sessions are closed.
    base = pathlib.Path(tempfile.mkdtemp(prefix="uitest-gnome-"))
    sessions = []
    try:
        for number in range(options.sessions):
            (base / str(number)).mkdir()
            sessions.append(Session(base / str(number), number))
        together([session.ready for session in sessions])
        # The suite needs a screen to name them.
        listed = subprocess.run(
            [sys.executable, str(HERE / "run.py"), "--list", *chosen, "--", *options.only],
            env=sessions[0].environment, stdout=subprocess.PIPE, text=True,
            check=True).stdout.splitlines()
        if not listed:
            print("no scenario has these words in its name")
            return 2
        alone = [name for name in listed if name.startswith("performance:")]
        shared = [name for name in listed if name not in alone]
        parts = [shared[i::options.sessions] for i in range(options.sessions)]
        codes = together([lambda s=s, p=p: s.play([*common, *p], results)
                          for s, p in zip(sessions, parts) if p])
        if alone:
            codes.append(sessions[0].play([*common, *alone], results))
    finally:
        for session in sessions:
            session.close()
        shutil.rmtree(base, ignore_errors=True)
    print(f"{len(listed)} scenarios, " + ("some failed" if any(codes) else "none failed"))
    return 1 if any(codes) else 0


if __name__ == "__main__":
    sys.exit(accept() if sys.argv[1:] == ["--accept"] else main())
