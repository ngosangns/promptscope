"""Window journeys, against the release build with the `devtools` feature.

Clicks use the default 1100x720 window. Screenshots are for a person to read.
"""

import os
import shutil
import subprocess

import fixtures
from app import App
from cli import logs

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(HERE)
# Points in the 1100x720 window.
SEARCH = (760, 66)  # the search box on a workspace page
RESCAN = (1042, 20)
UPDATE = (1016, 537)  # Settings, "Check for updates"


def install(home, cli_binary):
    """The CLI and its updater laid out as `task cli:install` does."""
    version = subprocess.run([cli_binary, "--version"], capture_output=True, text=True, check=True).stdout.split()[-1]
    share = os.path.join(home, ".local/share/promptscope/bin")
    bindir = os.path.join(home, ".local/bin")
    os.makedirs(share)
    os.makedirs(bindir)
    shutil.copy(cli_binary, os.path.join(share, f"promptscope-{version}"))
    subprocess.run(
        ["go", "build", "-ldflags", f"-X main.version={version}", "-o", os.path.join(share, f"promptscope-update-{version}"), "./cmd/promptscope"],
        cwd=os.path.join(REPO, "go"), check=True)
    os.symlink(f"../share/promptscope/bin/promptscope-{version}", os.path.join(bindir, "promptscope"))


def journeys(step, window_binary, cli_binary, root, workspace, shots):
    app = App(root, window_binary)
    install(app.home, cli_binary)

    def state():
        return app.send("state")

    def shot(name):
        app.shot(os.path.join(shots, name + ".png"))

    def ids():
        return {row["id"] for row in app.send("sessions", limit=100000)}

    def type_text(text):
        for char in text:
            app.key("space" if char == " " else char)
        app.settle(0.5)

    def rescan():
        app.send("overview")
        app.settle()
        before = state()["scans"]
        app.click(*RESCAN)
        app.wait(lambda: state()["scans"] > before, "the Rescan click to start a scan", 5)
        app.wait(lambda: not state()["busy"], "the rescan", 60)

    def open_session(ident, limit=30):
        app.send("open", id=ident)
        app.wait(lambda: not state()["busy"] and app.send("trail")["events"] > 0, f"the report of {ident}", limit)
        return app.send("trail")["events"]

    def workspace_page():
        app.send("overview")
        app.send("workspace", path=workspace)
        app.settle()

    shown = set()

    try:
        @step("W1 first use: an empty home says there are no sessions")
        def _():
            app.start()
            app.settle(1)
            assert state()["sessions"] == 0
            shot("01-first-use")

        @step("W2 the library: every agent the CLI lists is listed, hidden ones counted apart")
        def _():
            app.stop()
            shown.update(fixtures.library(app.home, workspace))
            app.start()
            app.settle(6)  # the start-up toast
            assert shown <= ids(), shown - ids()
            assert state()["shown"] == len(shown), (state()["shown"], len(shown))
            shot("02-overview")

        before = logs(app.home)

        @step("W3 open a session of every agent and read its report")
        def _():
            for ident in sorted(shown):
                open_session(ident)
            open_session("claude-code:claude-vi")
            shot("03-session-vietnamese")

        @step("W4 search in Vietnamese, however the accents are stored")
        def _():
            workspace_page()
            app.click(*SEARCH)
            type_text("tiếng việt")
            assert state()["shown"] == 1, f"decomposed title: {state()['shown']} shown"
            app.key("cmd-a")
            type_text("SỬA LỖI")
            assert state()["shown"] == 1, f"capitals: {state()['shown']} shown"
            shot("04-search-vietnamese")

        @step("W5 wrong input: a search that matches nothing says so and can be undone")
        def _():
            app.key("cmd-a")
            type_text("zzzz")
            assert state()["shown"] == 0
            shot("05-no-match")
            app.key("cmd-a")
            app.key("backspace")
            app.settle(0.5)
            assert state()["shown"] > 1

        @step("W6 keyboard only: Tab to search, Enter to the list, arrows open sessions")
        def _():
            workspace_page()
            total = state()["shown"]
            for _attempt in range(10):
                app.key("tab")
                type_text("z")
                if state()["shown"] == 0:
                    break
            assert state()["shown"] == 0, "Tab never reached the search box"
            app.key("backspace")
            app.settle(0.5)
            assert state()["shown"] == total
            app.key("enter")
            app.key("down")
            app.settle(1)
            first = state()["selected"]
            assert first, "Down opened nothing"
            app.key("down")
            app.settle(1)
            assert state()["selected"] not in (None, first)

        @step("W6b keyboard only: Escape leaves the session, Tab and arrows reach the sidebar")
        def _():
            app.key("escape")
            app.settle()
            assert state()["screen"] == "workspace" and state()["selected"] is None, state()["screen"]
            app.send("open", id="grok:grok-1")
            app.wait(lambda: not state()["busy"], "the report")
            app.key("escape")
            app.settle()
            assert state()["screen"] == "workspace", "Escape after opening without a click"
            # The sidebar is one Tab stop; arrows move inside it, Enter opens.
            for _attempt in range(12):
                app.key("tab")
                app.key("home")
                app.key("down")
                app.key("enter")
                app.settle(0.3)
                if state()["screen"] == "replay":
                    break
            assert state()["screen"] == "replay", "Tab never reached the sidebar"
            app.key("up")
            app.key("enter")
            app.settle()
            assert state()["screen"] == "overview"
            app.key("end")
            app.key("enter")
            app.settle()
            assert state()["screen"] == "workspace", "the last workspace did not open"

        @step("W6c prompt totals: every session is measured, whole library and one workspace")
        def _():
            app.send("overview")
            app.wait(lambda: state()["measured"] == state()["shown"], "the measurements", 30)
            everything = state()["standingBytes"]
            assert everything > 0
            app.settle(1)
            shot("05b-overview-totals")
            workspace_page()
            assert 0 < state()["standingBytes"] <= everything
            shot("05c-workspace-totals")

        @step("W7 filter by agent and go back")
        def _():
            workspace_page()
            total = state()["shown"]
            app.send("filter", source="codex")
            assert state()["shown"] == 1
            app.send("filter", source=None)
            assert state()["shown"] == total

        @step("W8 replay: play back the day and analyse one session")
        def _():
            app.send("replay", at=1.0, select="claude-code:claude-vi")
            app.settle(2)
            assert state()["screen"] == "replay"
            shot("06-replay")
            app.send("overview")

        @step("W9 light appearance stays after a restart")
        def _():
            app.send("theme", light=True)
            app.stop()
            app.start()
            app.settle(6)
            open_session("grok:grok-1")
            shot("07-light")
            app.send("settings")
            shot("08-settings-light")
            app.send("theme", light=False)

        @step("W10 sizes: 640 (the narrowest the window goes), 768 and 1280 wide")
        def _():
            for width, height in ((640, 800), (768, 900), (1280, 800)):
                app.send("resize", width=width, height=height)
                open_session("claude-code:claude-long")
                shot(f"09-{width}-session")
                workspace_page()
                shot(f"09-{width}-workspace")
                app.send("overview")
                shot(f"09-{width}-overview")
            app.send("resize", width=1100, height=720)
            app.settle(1)

        @step("W11 the tray popover lists live sessions")
        def _():
            app.wait(lambda: state()["live"]["sessions"], "live sessions")
            app.send("popover")
            app.settle(1.5)
            app.send("panel-shot", path=os.path.join(shots, "10-tray.png"))
            app.send("popover", open=False)

        @step("W12 nothing above changed a log")
        def _():
            assert logs(app.home) == before

        @step("W13 a growing log: live without a rescan, listed after one, gone once deleted")
        def _():
            added = fixtures.claude(app.home, "claude-new", workspace, "a session that just started")
            app.wait(lambda: any(row["id"] == "claude-code:claude-new" for row in state()["live"]["sessions"]), "the live row", 20)
            rescan()
            assert "claude-code:claude-new" in ids()
            events = open_session("claude-code:claude-new")
            with open(added, "a") as handle:
                handle.write(fixtures.lines(fixtures.claude_rows("claude-new", workspace, "and one more thing")))
                handle.write('{"type":"assistant","mess')  # still being written
            app.send("overview")
            assert open_session("claude-code:claude-new") > events
            os.remove(added)
            rescan()
            assert "claude-code:claude-new" not in ids()

        @step("W14 damaged logs: listed or left out, never a crash")
        def _():
            fixtures.damaged(app.home, workspace)
            rescan()
            assert shown <= ids(), shown - ids()
            titles = {row["id"]: row["title"] for row in app.send("sessions", limit=1000)}
            assert titles.get("claude-code:claude-badbyte") == "a session with a bad byte in it", titles.get("claude-code:claude-badbyte")
            for ident in sorted(ids() - shown):
                app.send("open", id=ident)
                app.wait(lambda: not state()["busy"], ident)
            shot("11-damaged")

        @step("W15 a 60 MB session opens within 30 s")
        def _():
            fixtures.huge(app.home, workspace)
            rescan()
            open_session("claude-code:claude-huge", 30)
            shot("12-huge")

        @step("W16 a full library: 1500 sessions are listed and stepped through")
        def _():
            fixtures.many(app.home, workspace, 1500)
            rescan()
            assert state()["sessions"] > 1500, state()["sessions"]
            app.send("overview")
            shot("13-full")
            app.send("open", id="claude-code:claude-bulk-0000")
            app.wait(lambda: not state()["busy"], "a bulk session")
            app.send("step", delta=-1)
            assert state()["selected"] != "claude-code:claude-bulk-0000"

        @step("W17 no network: an update check ends with a readable failure")
        def _():
            app.send("settings")
            app.settle()
            app.click(*UPDATE)
            app.wait(lambda: not state()["busy"] and "Checking" not in state()["status"] and state()["status"] != "Ready", "the update check", 40)
            shot("14-offline-update")
            status = state()["status"]
            assert "{" not in status and "exit 1" not in status, status[:200]
            app.send("settings", open=False)

        @step("W18 close to tray and reopen")
        def _():
            app.send("window", action="close")
            app.settle(1)
            app.send("window", action="reopen")
            app.settle(1.5)
            assert app.send("window")["main"]

        @step("W19 no panic or error in the app's output")
        def _():
            with open(app.log, errors="replace") as handle:
                text = handle.read()
            assert "panicked" not in text and "ERROR" not in text, text[:600]
    finally:
        app.stop()
