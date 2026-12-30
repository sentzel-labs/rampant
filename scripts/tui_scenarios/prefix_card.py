"""The prefix key arms the prefix, `?` opens the card of every key, Escape
closes it, and a command the TUI lacks says so."""


def run(tui):
    with tui.step("wait for the sidebar"):
        tui.wait(appears="fix the login bug", timeout=30)

    with tui.step("arm the prefix"):
        tui.keys("C-f")
        # The footer names the armed prefix: ⌃F … on macOS, Ctrl+F … elsewhere.
        tui.wait(appears="F …")
        state = tui.state()
        tui.check(state["prefix"] == {"armed": True, "card": False}, f"prefix {state['prefix']}")

    with tui.step("open the card"):
        tui.keys("?")
        screen = tui.wait(appears="Esc closes")
        tui.check("split" in screen, "the card lists no split keys")
        state = tui.state()
        tui.check(state["prefix"]["card"], "the card isn't open")

    with tui.step("close the card"):
        tui.keys("Esc")
        tui.wait(disappears="Esc closes")
        state = tui.state()
        tui.check(state["prefix"] == {"armed": False, "card": False}, f"prefix {state['prefix']}")

    with tui.step("a command the TUI lacks"):
        # From the palette (⌃F :): picking files in the system's dialog,
        # which a terminal has no way to show.
        tui.keys("C-f", ":")
        tui.type("attach-files")
        tui.keys("Enter")
        tui.wait(appears="not in the TUI yet")
        state = tui.state()
        tui.check("not in the TUI yet" in (state["message"] or ""), f"message {state['message']!r}")
