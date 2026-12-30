"""The changes panel: it opens beside the main area and maximises over it,
an edit in the worktree shows in its tree and diff, and a comment on a
changed line goes to the worktree's agent."""

from pathlib import Path


def run(tui):
    worktree = tui.seed["worktree"]
    (Path(worktree) / "README.md").write_text("# alpha\n\nLogin with a passkey.\n")

    with tui.step("select the worktree"):
        tui.wait(appears="write the docs", timeout=30)
        for _ in range(8):
            selected = tui.state()["selected"]
            if (selected or {}).get("kind") == "worktree" and \
                    str(selected["id"].get("path")) == worktree:
                break
            tui.keys("Down")
        selected = tui.state()["selected"]
        tui.check((selected or {}).get("kind") == "worktree", f"selected {selected}")

    with tui.step("open the changes"):
        tui.keys("C-f", "d")
        screen = tui.wait(appears="README.md", timeout=30)
        tui.check("Changes" in screen, "the panel isn't titled Changes")
        # Beside the main area: the line between them on its title row.
        title = next(line for line in screen.splitlines() if "Changes ·" in line)
        before = title.split("Changes ·")[0]
        tui.check(before.count("│") >= 2, f"not beside the main area: {title!r}")

    with tui.step("maximise it"):
        tui.keys("C-f", "C-e")
        tui.wait(appears="maximised", timeout=30)
        tui.wait(appears="+ Login with a passkey.", timeout=30)

    with tui.step("find the added line"):
        tui.keys("/")
        tui.type("passkey")
        screen = tui.wait(appears="1 of 1")
        tui.keys("Esc")

    with tui.step("comment on it and send"):
        tui.keys("Enter")
        tui.wait(appears="Comment:")
        tui.type("Say which browsers")
        tui.keys("Enter")
        tui.wait(appears="Say which browsers")
        tui.keys("S")
        tui.wait(appears="Sent 1 comment", timeout=30)
        message = tui.state()["message"] or ""
        tui.check("write the docs" in message, f"message {message!r}")

    with tui.step("close the panel"):
        tui.keys("Esc")
        tui.wait(disappears="Changes ·")
