"""The TUI connects to rampantd and lists the seeded project and agents;
opening an agent shows it in the main pane."""


def run(tui):
    with tui.step("connect and list the project"):
        screen = tui.wait(appears="alpha", timeout=30)
        state = tui.state()
        tui.check(state["connection"]["connected"], f"not connected: {state['connection']}")
        tui.check(state["focus"] == "sidebar", f"focus is {state['focus']}")
        screen = tui.wait(appears="fix the login bug", timeout=30)
        screen = tui.wait(appears="write the docs", timeout=30)
        tui.check("● Connected" in screen, "the footer doesn't say Connected")

    with tui.step("open the first agent"):
        tui.keys("Down")
        state = tui.state()
        tui.check(state["selected"] is not None, "nothing selected")
        # Down again until an agent is selected: the project's worktree
        # lines come first.
        for _ in range(6):
            if state["selected"]["kind"] == "session":
                break
            tui.keys("Down")
            state = tui.state()
        tui.check(state["selected"]["kind"] == "session", f"selected {state['selected']}")
        tui.keys("Enter")
        state = tui.state()
        tui.check(state["opened"] == state["selected"], f"opened {state['opened']}")
        title = state["view"]
        tui.check(title in ("fix the login bug", "write the docs"), f"view titled {title!r}")
        screen = tui.wait(appears="Claude Code")
        tui.check(title in screen.splitlines()[0], "the pane's title isn't on the first line")

    with tui.step("resize the screen"):
        tui.resize(100, 30)
        reply = tui.request("screen")
        tui.check(reply["width"] == 100 and len(reply["lines"]) == 30, "not resized")
        tui.check("● Connected" in reply["lines"][-1], "the footer isn't on the last line")
