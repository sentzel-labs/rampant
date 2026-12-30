"""Runs the TUI's scenarios: each in scripts/tui_scenarios/ against a fresh
headless rampant-tui on a throwaway channel (scripts/demo-tui).

usage: python3 scripts/tui_test.py [--no-build] [--binaries DIR] [--size WxH] [SCENARIO...]

A scenario is a file NAME.py with `run(tui)`; `tui` is a TUI here: the
control socket's requests (screen, keys, type, paste, resize, wait, state),
`seed` (the fixture's demo.env), `step(label)` and `check(ok, message)`.
A failed step prints the screen as it was. Standard library only.
"""

import argparse
from contextlib import contextmanager
import os
from pathlib import Path
import runpy
import subprocess
import sys
import time

SCRIPTS = Path(__file__).resolve().parent
SCENARIOS = SCRIPTS / "tui_scenarios"
DEMO = SCRIPTS / "demo-tui"
sys.path.insert(0, str(SCRIPTS))

import tui_control  # noqa: E402


class Failure(Exception):
    pass


class TUI(tui_control.Control):
    """The control socket of a demo, and the scenario's steps."""

    def __init__(self, socket, fixture):
        super().__init__(socket)
        self.seed = dict(line.split("=", 1)
                         for line in (Path(fixture) / "demo.env").read_text().splitlines())
        self.steps = []

    @contextmanager
    def step(self, label):
        print(f"  {label}", flush=True)
        start = time.monotonic()
        try:
            yield
        except tui_control.ControlError as error:
            lines = error.reply.get("lines") or self._screen_or_none()
            raise Failure(f"{label}: {error}\n{_framed(lines)}") from None
        except Failure as error:
            raise Failure(f"{label}: {error}\n{_framed(self._screen_or_none())}") from None
        self.steps.append((label, round(time.monotonic() - start, 3)))

    def check(self, ok, message):
        if not ok:
            raise Failure(message)

    def _screen_or_none(self):
        try:
            return self.request("screen")["lines"]
        except (OSError, tui_control.ControlError):
            return None


def _framed(lines):
    if lines is None:
        return "(no screen)"
    return "\n".join(f"  │{line}" for line in lines)


def scenarios(names):
    found = sorted(p.stem for p in SCENARIOS.glob("*.py") if not p.stem.startswith("_"))
    for name in names:
        if name not in found:
            raise SystemExit(f"tui_test: no scenario {name!r}; there are {', '.join(found)}")
    return names or found


def scenario():
    """Inside demo-tui: runs one scenario on its demo."""
    name = sys.argv[2]
    run = runpy.run_path(str(SCENARIOS / f"{name}.py"))["run"]
    with TUI(os.environ["RAMPANT_TUI_SOCKET"], os.environ["RAMPANT_TUI_DEMO"]) as tui:
        try:
            run(tui)
        except Failure as error:
            print(f"FAIL {name}: {error}", flush=True)
            return 1
    print(f"ok {name}: {len(tui.steps)} steps", flush=True)
    return 0


def main():
    if sys.argv[1:2] == ["--scenario"]:
        return scenario()
    parser = argparse.ArgumentParser(prog="scripts/tui_test.py", description=__doc__.split("\n\n")[0])
    parser.add_argument("--no-build", action="store_true")
    parser.add_argument("--binaries")
    parser.add_argument("--size", default="120x40")
    parser.add_argument("names", nargs="*", metavar="SCENARIO")
    args = parser.parse_args()
    names = scenarios(args.names)
    demo = [sys.executable, str(DEMO), "--size", args.size]
    if args.binaries:
        demo += ["--binaries", args.binaries]
    if not args.no_build and not args.binaries:
        # Once for every scenario.
        if subprocess.run([*demo, "--build-only"], check=False).returncode != 0:
            print("tui_test: the build failed", flush=True)
            return 1
    failed = []
    for name in names:
        print(f"tui_test: {name}", flush=True)
        start = time.monotonic()
        argv = [*demo, "--no-build", "--", sys.executable, str(Path(__file__).resolve()),
                "--scenario", name]
        status = subprocess.run(argv, check=False).returncode
        took = time.monotonic() - start
        if status != 0:
            failed.append(name)
        print(f"tui_test: {name} {'passed' if status == 0 else 'FAILED'} in {took:.1f}s", flush=True)
    print(f"tui_test: {len(names) - len(failed)} passed, {len(failed)} failed"
          + (f" ({', '.join(failed)})" if failed else ""), flush=True)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
