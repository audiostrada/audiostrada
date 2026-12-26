#!/usr/bin/env python3
"""Measures how much of the code the tests run, without counting the tests themselves.

  scripts/coverage.py                          # the whole workspace, a table by crate
  scripts/coverage.py -p audiostrada-midi      # arguments go to scripts/test.sh
  scripts/coverage.py --show timeline/headers  # the lines missed in files of the last measure

Needs cargo-llvm-cov. The build and the report stay in target/cov.
"""

import collections
import os
import pathlib
import re
import shlex
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
TARGET = ROOT / "target" / "cov"
REPORT = TARGET / "report.lcov"
TESTS = re.compile(r"(^|/)(\w+_)?(tests?|benches|examples)/|(^|/)(tests|\w+_tests|test_\w+)\.rs$")


def measure(args):
    TARGET.mkdir(parents=True, exist_ok=True)
    for old in TARGET.glob("*.prof*"):
        old.unlink()
    # The report reads every binary it finds: those of older sources would count as never run.
    for built in TARGET.glob("debug/build/audiostrada-*"):
        shutil.rmtree(built)
    env = dict(os.environ, CARGO_TARGET_DIR=str(TARGET))
    shown = subprocess.run(
        ["cargo", "llvm-cov", "show-env", "--sh"],
        cwd=ROOT, env=env, capture_output=True, text=True, check=True,
    ).stdout
    for name, value in re.findall(r"^export (\w+)=(.*)$", shown, re.M):
        env[name] = shlex.split(value)[0] if value else ""
    tests = subprocess.run(
        ["scripts/test.sh", "--no-fail-fast", *(args or ["--workspace"])], cwd=ROOT, env=env
    )
    subprocess.run(
        ["nice", "cargo", "llvm-cov", "report", "--lcov", "--output-path", str(REPORT)],
        cwd=ROOT, env=env, check=True,
    )
    return tests.returncode


def tests_start(lines):
    """The first line of the tests' module at the end of a file."""
    for i, line in enumerate(lines):
        if line.startswith("#[cfg(test)]"):
            if any(re.match(r"mod \w+ \{", after) for after in lines[i + 1 : i + 4]):
                return i + 1
    return len(lines) + 1


def read():
    """The lines of each file: their number, and whether a test ran them."""
    files, name, end = {}, None, 0
    for line in REPORT.read_text().splitlines():
        if line.startswith("SF:"):
            path = pathlib.Path(line[3:])
            name = None
            if path.is_relative_to(ROOT / "crates") and path.exists():
                rel = str(path.relative_to(ROOT / "crates"))
                if not TESTS.search(rel) and not rel.startswith("audiostrada-test-plugin"):
                    name, end = rel, tests_start(path.read_text().splitlines())
                    files[name] = {}
        elif line.startswith("DA:") and name:
            number, hits = line[3:].split(",")[:2]
            if int(number) < end:
                files[name][int(number)] = int(hits) > 0
    return files


def table(rows):
    for name, (run, count) in rows:
        print(f"{100 * run / max(count, 1):6.1f} %  {count - run:6} missed of {count:6}  {name}")


def main():
    args = sys.argv[1:]
    if args[:1] == ["--show"]:
        for name, lines in read().items():
            if not any(part in name for part in args[1:]):
                continue
            source = (ROOT / "crates" / name).read_text().splitlines()
            print(f"== {name}")
            last = 0
            for number in sorted(n for n, run in lines.items() if not run):
                if number > last + 1:
                    print("  ...")
                print(f"{number:5} {source[number - 1]}")
                last = number
        return 0
    status = 0 if args == ["--report"] else measure(args)
    crates, files = collections.defaultdict(lambda: (0, 0)), {}
    for name, lines in read().items():
        files[name] = (sum(lines.values()), len(lines))
        crate = name.split("/")[0]
        crates[crate] = tuple(a + b for a, b in zip(crates[crate], files[name]))
    print("\nFiles with the most lines missed")
    table(sorted(files.items(), key=lambda f: f[1][0] - f[1][1])[:60])
    print("\nCrates")
    table(sorted(crates.items(), key=lambda c: -c[1][0] / max(c[1][1], 1)))
    table([("total", tuple(map(sum, zip(*crates.values()))))])
    return status


if __name__ == "__main__":
    sys.exit(main())
