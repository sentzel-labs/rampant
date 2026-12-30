"""The footer is the status bar; `s` opens its details, where banners
are turned on; `p` peeks at an agent and `w` lists its worktree's
processes."""


def run(tui):
    with tui.step("wait for the sidebar and the bar"):
        screen = tui.wait(appears="fix the login bug", timeout=30)
        footer = screen.splitlines()[-1]
        tui.check("● Connected" in footer, f"the footer is {footer!r}")
        tui.check("sessions" in screen, "the bar doesn't count the sessions")

    with tui.step("open the status details"):
        tui.keys("s")
        screen = tui.wait(appears="Notifications")
        for part in ("Connection", "Agents", "Banners off"):
            tui.check(part in screen, f"the details lack {part!r}")

    with tui.step("turn banners on"):
        # The banner line is the last that does something.
        tui.keys(*["Down"] * 30, "Enter")
        tui.wait(appears="Banners on")
        tui.keys("Esc")
        tui.wait(disappears="Notifications")

    with tui.step("peek at an agent"):
        state = tui.state()
        for _ in range(8):
            if state["selected"] and state["selected"]["kind"] == "session":
                break
            tui.keys("Down")
            state = tui.state()
        tui.check(state["selected"]["kind"] == "session", f"selected {state['selected']}")
        tui.keys("p")
        tui.wait(appears="Open the agent")
        tui.keys("Esc")
        tui.wait(disappears="Open the agent")

    with tui.step("list the worktree's processes"):
        tui.keys("w")
        tui.wait(appears="Processes in")
        tui.keys("Esc")
        tui.wait(disappears="Processes in")
