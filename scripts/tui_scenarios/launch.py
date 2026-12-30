"""The new agent flow: the prefix's `a n` opens a new agent tab with the
launch sheet in its new worktree form, a prompt written there makes a
worktree named from it, and the agent started there takes the tab."""


def run(tui):
    with tui.step("wait for the sidebar"):
        tui.wait(appears="fix the login bug", timeout=30)

    with tui.step("open the new worktree sheet"):
        tui.keys("C-f", "a", "n")
        screen = tui.wait(appears="The agent works in a new worktree.", timeout=30)
        tui.check("Branch" in screen and "Base" in screen, "the form has no branch and base")

    with tui.step("an empty prompt is refused"):
        tui.keys("Enter")
        tui.wait(appears="Write a prompt to start with.")

    with tui.step("write the prompt and start"):
        tui.type("done with the launch")
        tui.keys("Enter")
        tui.wait(disappears="The agent works in a new worktree.", timeout=60)
        tui.wait(appears="done-with-the-launch", timeout=60)
        state = tui.state()
        tui.check(state["message"] is None or "Couldn't" not in state["message"],
                  f"message {state['message']!r}")

    with tui.step("the new agent tab and its sheet close with Escape"):
        tui.keys("C-f", "a", "c")
        tui.wait(appears="The agent works in", timeout=30)
        tui.keys("Esc")
        tui.wait(disappears="alt-a agent")
