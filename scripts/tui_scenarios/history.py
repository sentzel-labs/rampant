"""Archiving and restoring: an agent archived from the palette leaves the
sidebar, the archived sessions' list reads its transcript read-only and
restores it; History and the usage page open from the palette and leave
for the sidebar on Escape."""


def palette(tui, name):
    tui.keys("C-f", ":")
    tui.type(name)
    tui.wait(appears=f"{name} · Tab")
    tui.keys("Enter")


def select(tui, session):
    for _ in range(10):
        selected = tui.state()["selected"] or {}
        if selected.get("kind") == "session" and str(selected.get("id")) == session:
            return
        tui.keys("Down")
    selected = tui.state()["selected"] or {}
    tui.check(str(selected.get("id")) == session, f"selected {selected}")


def run(tui):
    session = tui.seed["session_docs"]

    with tui.step("archive an agent from the palette"):
        tui.wait(appears="write the docs", timeout=30)
        select(tui, session)
        tui.keys("Enter")
        tui.wait(appears="Done.", timeout=30)
        tui.keys("C-f", "h")
        select(tui, session)
        palette(tui, "archive-session")
        tui.wait(appears="Undo", timeout=30)

    with tui.step("the archived list reads its transcript read-only"):
        palette(tui, "restore-session")
        screen = tui.wait(appears="1 archived session", timeout=30)
        tui.check("write the docs" in screen, "the archived agent isn't listed")
        tui.check("Every archived session in History" in screen, "no way to History")
        tui.keys("C-o")
        screen = tui.wait(appears="Archived · read-only", timeout=30)
        tui.wait(appears="Done.", timeout=30)
        tui.check("write the docs" in screen, "the header doesn't name it")

    with tui.step("restore it from its transcript"):
        tui.keys("C-r")
        tui.wait(disappears="Archived · read-only", timeout=30)
        tui.wait(appears="write the docs  Claude Code ·", timeout=30)

    with tui.step("History lists past sessions and searches them"):
        palette(tui, "show-history")
        screen = tui.wait(appears="Search past sessions…", timeout=30)
        tui.check(tui.state()["focus"] == "main", "History doesn't have the keyboard")
        tui.wait(disappears="Searching…", timeout=30)
        tui.keys("C-t")
        tui.wait(appears="Filters")
        tui.wait(appears="Any agent")
        tui.keys("Esc")
        tui.wait(disappears="Other tools' sessions")
        tui.type("docs")
        tui.wait(appears="› docs")
        tui.wait(disappears="Searching…", timeout=30)
        tui.keys("Esc", "Esc")
        tui.check(tui.state()["focus"] == "sidebar", "Escape didn't leave History")

    with tui.step("the usage page adds up what was used"):
        palette(tui, "show-usage")
        screen = tui.wait(appears="All agents", timeout=30)
        tui.wait(disappears="Adding up what was used", timeout=30)
        tui.keys("r")
        tui.wait(appears="Last 30 days")
        tui.keys("Esc")
        tui.wait(disappears="Last 30 days")
        tui.keys("Esc")
        tui.check(tui.state()["focus"] == "sidebar", "Escape didn't leave the usage page")
