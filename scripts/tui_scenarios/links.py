"""Rampant links: one pasted into the sidebar opens its agent, the
sidebar's `o` asks for one, a link of another installation says so, and
the toggle-browser command says when the agent has no page to show."""


def link_scheme(channel):
    return "rampant" if channel == "stable" else "rampant-" + channel.replace("_", ".")


def run(tui):
    scheme = link_scheme(tui.seed["channel"])
    docs = tui.seed["session_docs"]
    fix = tui.seed["session_fix"]

    with tui.step("paste an agent's link into the sidebar"):
        tui.wait(appears="write the docs", timeout=30)
        tui.paste(f"{scheme}://session/{docs}")
        tui.wait(appears="Opened write the docs", timeout=10)
        opened = tui.state()["opened"] or {}
        tui.check(str(opened.get("id")) == docs, f"opened {opened}")

    with tui.step("type a link into the prompt the sidebar's o opens"):
        tui.keys("C-f", "h")
        tui.check(tui.state()["focus"] == "sidebar", "the sidebar hasn't the keyboard")
        tui.keys("o")
        tui.wait(appears="Open a Rampant link")
        tui.paste(f"{scheme}://session/{fix}")
        tui.keys("Enter")
        tui.wait(appears="Opened fix the login bug", timeout=10)
        tui.check(tui.state()["overlay"] is None, "the prompt stayed open")

    with tui.step("a link of another installation says so"):
        tui.keys("C-f", "h")
        tui.paste("rampant-elsewhere://session/x")
        tui.wait(appears="another Rampant installation", timeout=10)

    with tui.step("an agent without a server has no page to open"):
        tui.keys("C-f", ":")
        tui.type("toggle-browser")
        tui.wait(appears="toggle-browser")
        tui.keys("Enter")
        tui.wait(appears="No page yet", timeout=10)
