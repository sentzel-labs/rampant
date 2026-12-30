"""The prefix key arms the prefix, `?` opens the card of every key, Escape
closes it, and a terminal command with no terminal shown says what to do."""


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

    with tui.step("a terminal command with no terminal shown"):
        # From the palette (⌃F :): adding a terminal's selection to a chat
        # says to show a terminal first.
        tui.keys("C-f", ":")
        tui.type("terminal-add-to-chat")
        tui.keys("Enter")
        tui.wait(appears="Show a terminal first")
        state = tui.state()
        tui.check("Show a terminal first" in (state["message"] or ""), f"message {state['message']!r}")
