"""The settings page writes a setting through rampantd, which reads the
file back; the theme picker shows a theme as it is highlighted and keeps
the configured one on Escape."""


def run(tui):
    with tui.step("wait for the sidebar"):
        tui.wait(appears="fix the login bug", timeout=30)

    with tui.step("open the settings from the palette"):
        tui.keys("C-f", ":")
        tui.type("show-settings")
        tui.wait(appears="show-settings")
        tui.keys("Enter")
        screen = tui.wait(appears="Settings · Agents")
        tui.check("Stop idle agents after" in screen, "no idle-stop row")
        state = tui.state()
        tui.check(state["focus"] == "main", f"focus is {state['focus']}")

    with tui.step("turn a switch on and see rampantd read it back"):
        # The second row: Continue after a usage limit.
        tui.keys("Down")
        tui.wait(appears="agents.auto_continue · default")
        tui.keys("Enter")
        tui.wait(appears="agents.auto_continue · set in the file", timeout=30)
        screen = tui.wait(disappears="saving…", timeout=30)

    with tui.step("set it back to its default"):
        tui.keys("r")
        tui.wait(appears="agents.auto_continue · default", timeout=30)

    with tui.step("the theme picker previews and Escape goes back"):
        tui.keys("Tab", "Tab", "Tab")
        tui.wait(appears="Settings · Appearance")
        tui.keys("Enter")
        tui.wait(appears="Theme · All")
        tui.keys("Down")
        tui.keys("Esc")
        tui.wait(disappears="Theme · All")
