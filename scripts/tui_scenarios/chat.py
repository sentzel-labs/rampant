"""The chat: an agent's transcript shows its earlier reply, a prompt from
the composer gets its answer, and an approval the agent asks for is
answered from the dock with the prefix's approve key."""

import time


def run(tui):
    session = tui.seed["session_docs"]

    with tui.step("open the agent that answered"):
        tui.wait(appears="write the docs", timeout=30)
        for _ in range(10):
            selected = tui.state()["selected"] or {}
            if selected.get("kind") == "session" and str(selected.get("id")) == session:
                break
            tui.keys("Down")
        selected = tui.state()["selected"] or {}
        tui.check(str(selected.get("id")) == session, f"selected {selected}")
        tui.keys("Enter")
        screen = tui.wait(appears="› done", timeout=30)
        tui.check("write the docs  Claude Code ·" in screen, "the header doesn't name the harness")
        tui.wait(appears="Done.", timeout=30)

    with tui.step("send a prompt and read the reply"):
        tui.wait(disappears="loading", timeout=30)
        tui.type("done again")
        tui.keys("Enter")
        tui.wait(appears="› done again", timeout=30)
        tui.wait(appears="· idle", timeout=30)

    with tui.step("answer an approval from the dock"):
        tui.type("approval")
        tui.keys("Enter")
        screen = tui.wait(appears="Allow Bash to run this command?", timeout=30)
        tui.check("$ cargo test --workspace" in screen, "the command isn't in the card")
        # Keys answer a card once it has shown for a moment.
        time.sleep(0.8)
        tui.keys("C-f", "y")
        tui.wait(disappears="Allow Bash to run this command?", timeout=30)
        tui.wait(appears="· idle", timeout=30)

    with tui.step("scroll the transcript and find in it"):
        tui.keys("Tab")
        tui.keys("PageUp")
        tui.keys("/")
        tui.type("again")
        tui.wait(appears="1 of 1")
        tui.keys("Esc")
