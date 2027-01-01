"""Review, evidence first: the worktree whose agent finished a commit
waits in the review queue; its evidence opens before its diff; rejecting
sends the agent a note and offers to make it a rule; approving merges it."""

import subprocess
import time
from pathlib import Path


def palette(tui, name):
    tui.keys("C-f", ":")
    tui.type(name)
    tui.wait(appears=f"{name} · Tab")
    tui.keys("Enter")


def open_feature(tui):
    palette(tui, "review")
    tui.wait(appears="Waiting for review")
    tui.wait(appears="lines changed", timeout=30)
    tui.keys("Enter")
    tui.wait(appears="Review · feature/login")
    tui.wait(appears="Checks", timeout=30)


def run(tui):
    worktree = Path(tui.seed["worktree"])
    project = tui.seed["project"]
    (worktree / "NOTES.md").write_text("Login with a passkey.\n")
    subprocess.run(["git", "-C", worktree, "add", "NOTES.md"], check=True)
    subprocess.run(["git", "-C", worktree, "commit", "-q", "-m", "Add notes"], check=True)

    with tui.step("the worktree waits for review"):
        tui.wait(appears="write the docs", timeout=30)
        open_feature(tui)
        text = tui.screen()
        for part in ("Approve: merge into main", "Reject with a note…",
                     "Reward-hacking signals", "Diff"):
            tui.check(part in text, f"the evidence lacks {part!r}")

    with tui.step("reject it with a note"):
        tui.keys("Down", "Enter")
        tui.wait(appears="Reject · feature/login")
        tui.type("say which browsers")
        tui.keys("Enter")
        tui.wait(appears="Make this a rule")
        tui.keys("Esc")
        tui.wait(disappears="Make this a rule")

    with tui.step("approve it: it merges"):
        # The agent answers the note, then is done again.
        open_feature(tui)
        tui.keys("Enter")
        tui.wait(appears="Merged", timeout=60)
        end = time.monotonic() + 30
        while time.monotonic() < end:
            log = subprocess.run(["git", "-C", project, "log", "--format=%s", "main"],
                                 capture_output=True, text=True).stdout
            if "Add notes" in log:
                break
            time.sleep(0.2)
        tui.check("Add notes" in log, f"main has {log!r}")
