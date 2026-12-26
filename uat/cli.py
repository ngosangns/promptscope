"""CLI journeys, run against the release binary."""

import hashlib
import json
import os
import subprocess
import time

import fixtures


def logs(home):
    """Hash of every agent log under `home`. The tool's own files are left out."""
    found = {}
    for folder, dirs, files in os.walk(home):
        dirs[:] = [d for d in dirs if d not in ("Library", ".local", ".promptscope")]
        for name in files:
            path = os.path.join(folder, name)
            with open(path, "rb") as handle:
                found[path] = hashlib.sha256(handle.read()).hexdigest()
    return found


class Cli:
    def __init__(self, binary, home):
        self.binary, self.home = binary, home
        self.env = {"HOME": home, "PATH": "/usr/bin:/bin:/opt/homebrew/bin"}

    def run(self, *args, code=0, limit=60):
        done = subprocess.run([self.binary, *args], env=self.env, capture_output=True, text=True, timeout=limit)
        assert done.returncode == code, f"{' '.join(args)}: exit {done.returncode}, wanted {code}: {done.stderr[:400]}"
        assert "panicked" not in done.stderr, done.stderr[:400]
        return done.stdout

    def json(self, *args, **kwargs):
        return json.loads(self.run(*args, "--json", **kwargs))

    def ids(self, *args):
        return {row["id"] for row in self.json("sessions", "list", *args)["sessions"]}


def journeys(step, cli, shown, workspace, root):
    @step("C1 first use: an empty home lists nothing and says so without failing")
    def _():
        empty = os.path.join(root, "empty")
        os.makedirs(empty, exist_ok=True)
        other = Cli(cli.binary, empty)
        assert other.ids() == set()
        other.run("scan")

    @step("C2 list: every agent's session, temporary and subagent ones hidden")
    def _():
        assert cli.ids() == shown, cli.ids() ^ shown

    @step("C3 open each session: show and report answer for every agent")
    def _():
        for ident in sorted(shown):
            cli.run("sessions", "show", ident)
            report = cli.json("report", ident)
            assert report.get("entries"), f"{ident}: no events"

    @step("C4 counting: recorded tokens, skill reads and Vietnamese titles")
    def _():
        assert cli.json("report", "claude-code:claude-vi")["promptTokens"] == 1050
        assert cli.json("report", "codex:codex-1")["promptTokens"] == 2000
        grok = cli.json("report", "grok:grok-1")
        skill = [s for s in grok["skills"] if s["name"] == "alpha-skill"]
        assert skill and skill[0]["readCount"] == 1, grok["skills"]
        titles = {row["id"]: row["title"] for row in cli.json("sessions", "list")["sessions"]}
        assert titles["claude-code:claude-vi"] == fixtures.VIETNAMESE

    @step("C5 wrong input: usage, missing session and unreadable log have their own exits")
    def _():
        cli.run("nonsense", code=2)
        cli.run("sessions", "show", code=2)
        cli.run("sessions", "show", "claude-code:nobody", code=3)
        cli.run("report", "claude-code", "/nowhere.jsonl", code=3)
        error = json.loads(cli.run("report", "claude-code:nobody", "--json", code=3))
        assert error["error"], error

    @step("C6 damaged logs: list, scan and report survive them")
    def _():
        fixtures.damaged(cli.home, workspace)
        found = cli.ids()
        assert shown <= found
        assert "claude-code:claude-torn" in found
        cli.run("scan", limit=60)
        for ident in sorted(found - shown):
            done = subprocess.run([cli.binary, "report", ident], env=cli.env, capture_output=True, text=True, timeout=60)
            assert done.returncode in (0, 4), f"{ident}: exit {done.returncode} {done.stderr[:300]}"
            assert "panicked" not in done.stderr
        titles = {row["id"]: row["title"] for row in cli.json("sessions", "list")["sessions"]}
        assert titles["claude-code:claude-badbyte"] == "a session with a bad byte in it", titles["claude-code:claude-badbyte"]
        assert cli.json("report", "claude-code:claude-torn")["promptTokens"] == 1050

    @step("C7 huge log: a 60 MB session with a 20 MB line reports in under 30 s")
    def _():
        fixtures.huge(cli.home, workspace)
        started = time.time()
        report = cli.json("report", "claude-code:claude-huge", limit=120)
        assert report["promptTokens"] == 1050
        assert time.time() - started < 30, time.time() - started

    @step("C8 reading changes nothing: every log is byte for byte the same")
    def _():
        before = logs(cli.home)
        cli.run("scan")
        for ident in sorted(cli.ids()):
            subprocess.run([cli.binary, "report", ident], env=cli.env, capture_output=True, timeout=60)
        cli.run("watch", "--once")
        assert logs(cli.home) == before

    @step("C9 watch: one snapshot, then exit")
    def _():
        first = cli.run("watch", "--once", "--json").splitlines()[0]
        assert json.loads(first)

    @step("C10 integrators: api, schema, version and skill install/check")
    def _():
        cli.json("api")
        cli.json("schema")
        cli.run("version")
        dest = os.path.join(root, "skill")
        cli.run("skill", "install", "--dest", dest)
        cli.run("skill", "check", "--dest", dest)
        with open(os.path.join(dest, "SKILL.md"), "a") as handle:
            handle.write("edited\n")
        cli.run("skill", "check", "--dest", dest, code=8)
