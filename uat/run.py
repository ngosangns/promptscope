#!/usr/bin/env python3
"""User journeys on the built CLI and window, over invented sessions.

    task uat                     build, then run everything
    uat/run.py --only cli        CLI journeys only (no window)
    uat/run.py --shots DIR       keep the screenshots in DIR
"""

import argparse
import os
import shutil
import sys
import tempfile
import traceback

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(HERE)
sys.path.insert(0, HERE)

import cli as cli_journeys  # noqa: E402
import fixtures  # noqa: E402


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--only", choices=["cli", "window"])
    parser.add_argument("--shots")
    args = parser.parse_args()

    binary = os.path.join(REPO, "rust/target/release/promptscope")
    window = os.path.join(REPO, "apps/promptscope-gpui/target/release/promptscope-gpui")
    # /tmp keeps the dev socket's path under the 104 byte limit. The workspace
    # sits in the repo: under /tmp its sessions would be hidden as temporary.
    root = tempfile.mkdtemp(prefix="psuat-", dir="/tmp")
    work = os.path.join(HERE, ".work")
    shutil.rmtree(work, ignore_errors=True)
    shots = os.path.abspath(args.shots) if args.shots else os.path.join(work, "shots")
    os.makedirs(shots, exist_ok=True)
    failures = []
    passed = []

    def step(name):
        def run(body):
            try:
                body()
                passed.append(name)
                print(f"pass  {name}", flush=True)
            except Exception as error:  # every journey runs; the exit code tells
                failures.append(name)
                print(f"FAIL  {name}\n      {error}", flush=True)
                if not isinstance(error, AssertionError):
                    traceback.print_exc()
            return body
        return run

    try:
        if args.only != "window":
            home = os.path.join(root, "cli")
            workspace = os.path.join(work, "ws-cli", "app")
            shown = fixtures.library(home, workspace)
            cli_journeys.journeys(step, cli_journeys.Cli(binary, home), shown, workspace, root)
        if args.only != "cli":
            import window as window_journeys
            window_journeys.journeys(step, window, binary, os.path.join(root, "w"), os.path.join(work, "ws-window"), shots)
    finally:
        shutil.rmtree(root, ignore_errors=True)
    print(f"\n{len(passed)} passed, {len(failures)} failed")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
