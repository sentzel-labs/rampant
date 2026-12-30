"""Back and forward retrace the agents shown, as the desktop app's
navigate-back and navigate-forward do."""


def palette(tui, command):
    tui.keys("C-f", ":")
    tui.wait(appears="Commands")
    tui.type(command)
    tui.keys("Enter")


def run(tui):
    with tui.step("wait for both agents"):
        tui.wait(appears="fix the login bug", timeout=30)
        tui.wait(appears="write the docs", timeout=30)

    with tui.step("show one agent, then the other"):
        # ⌃F ) and ( show the next and the previous sidebar line: these
        # end on the first agent's, whatever showed before.
        tui.keys("C-f", ")", "C-f", "(")
        first = tui.state()["view"]
        tui.keys("C-f", ")")
        second = tui.state()["view"]
        tui.check({first, second} == {"fix the login bug", "write the docs"},
                  f"shown {first!r} then {second!r}")

    with tui.step("back to the first"):
        palette(tui, "navigate-back")
        state = tui.state()
        tui.check(state["view"] == first, f"view {state['view']!r}")

    with tui.step("forward to the second"):
        palette(tui, "navigate-forward")
        state = tui.state()
        tui.check(state["view"] == second, f"view {state['view']!r}")
