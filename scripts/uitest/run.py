#!/usr/bin/env python3
"""Plays the acceptance scenarios on a real AudioStrada, with the mouse and the keyboard.

  python scripts/uitest/run.py                    # every scenario, on the release build
  python scripts/uitest/run.py midi "fade"        # those whose file or name has one of these
  python scripts/uitest/run.py --list             # their names
  python scripts/uitest/run.py --app <path> ...   # another executable

See README.md beside this file. Leave the mouse and the keyboard alone meanwhile: a scenario
someone disturbs is played again once they are done.
"""

import argparse
import importlib
import json
import pathlib
import platform
import sys
import tempfile
import time
import traceback

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
ROOT = pathlib.Path(__file__).resolve().parents[2]

from driver.app import App, Failed, Skipped, UserIsHere, clean, wait_for_quiet  # noqa: E402
from scenarios import FILES, SCENARIOS  # noqa: E402


def play(scenario, app, folder, port):
    """Plays a scenario on an application of its own; gives what went wrong, or None."""
    clean(folder)
    running = []

    def start(**options):
        running.append(App(app, folder, port=port, **options))
        return running[-1]

    try:
        scenario.play(start)
        for one in running:
            if not one.closed and one.process.poll() not in (None, 0):
                one.alive()
            if one.complaints():
                return "the log says: " + "; ".join(one.complaints()[:3])
        return None
    except (UserIsHere, Skipped):
        raise
    except Exception as e:  # A mistake of the scenario stops only itself.
        where = traceback.extract_tb(e.__traceback__)
        lines = [f"{pathlib.Path(f.filename).name}:{f.lineno}" for f in where
                 if "scenarios" in f.filename]
        problem = f"{e if isinstance(e, Failed) else repr(e)} ({' < '.join(lines[::-1])})"
        try:
            running[-1].pictures(folder)
        except Exception:  # The application may be gone.
            pass
        return problem
    finally:
        for one in running:
            one.close()


def main():
    for stream in (sys.stdout, sys.stderr):
        stream.reconfigure(encoding="utf-8", errors="replace")
    arguments = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    arguments.add_argument("only", nargs="*", help="words found in a file's or scenario's name")
    arguments.add_argument("--without", help="leaves out those with this in their name")
    arguments.add_argument("--app", type=pathlib.Path, help="the executable to test")
    arguments.add_argument("--list", action="store_true", help="names the scenarios")
    arguments.add_argument("--once", action="store_true", help="does not play failures again")
    arguments.add_argument("--results", type=pathlib.Path, help="where the folders are kept")
    arguments.add_argument("--port", type=int, default=47855, help="of the control channel")
    options = arguments.parse_args()

    for file in FILES:
        importlib.import_module(f"scenarios.{file}")
    chosen = [s for s in SCENARIOS
              if not options.only or any(w.lower() in s.label.lower() for w in options.only)]
    if options.without:
        chosen = [s for s in chosen if options.without.lower() not in s.label.lower()]
    if options.list:
        for s in chosen:
            print(s.label)
        return 0
    if not chosen:
        print("no scenario has these words in its name")
        return 2
    name = "audiostrada.exe" if sys.platform == "win32" else "audiostrada"
    app = (options.app or ROOT / "target" / "release" / name).resolve()
    if not app.exists():
        print(f"{app} is missing: build it with scripts/build.sh")
        return 2
    results = options.results or pathlib.Path(tempfile.gettempdir()) / "audiostrada-uitest"
    results = results.resolve()
    results.mkdir(parents=True, exist_ok=True)

    failed, missed, figures, began = [], [], {}, time.perf_counter()
    for scenario in chosen:
        folder = results / scenario.slug
        problems, skipped = [], None
        while True:
            wait_for_quiet()
            before = time.perf_counter()
            try:
                problem = play(scenario, app, folder, options.port)
            except UserIsHere as e:
                print(f"  disturbed: {e}", flush=True)
                continue
            except Skipped as e:
                skipped = e
                break
            took = time.perf_counter() - before
            if problem:
                problems.append(problem)
            # A failure is believed when it happens twice.
            if problem and len(problems) < 2 and not options.once:
                continue
            break
        if skipped:
            missed.append(scenario)
            print(f"skipped {scenario.label}: {skipped}", flush=True)
            continue
        if problem:
            failed.append(scenario)
            print(f"FAILED  {scenario.label} ({took:.0f} s)", flush=True)
            for p in dict.fromkeys(problems):
                print(f"        {p}", flush=True)
            print(f"        {folder}", flush=True)
        else:
            again = f", the second time; first: {problems[0]}" if problems else ""
            print(f"ok      {scenario.label} ({took:.0f} s{again})", flush=True)
        if scenario.figures:
            figures[scenario.label] = scenario.figures
            for what, value in scenario.figures.items():
                print(f"        {what}: {value}", flush=True)
    if figures:
        report = {"system": platform.platform(), "app": str(app), "figures": figures}
        (results / "figures.json").write_text(json.dumps(report, indent=1), "utf-8")
    took = time.perf_counter() - began
    played = len(chosen) - len(missed)
    print(f"\n{played - len(failed)} of {played} passed in {took:.0f} s"
          + (f", {len(missed)} skipped" if missed else ""))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
