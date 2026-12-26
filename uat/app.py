"""The window under test: its own HOME and TMPDIR, driven over the dev socket.

Nothing here reads the real home, raises the window or moves the pointer.
"""

import json
import os
import socket
import subprocess
import time


class App:
    def __init__(self, root, binary):
        self.home = os.path.join(root, "h")
        self.tmp = os.path.join(root, "t")
        self.binary = binary
        self.log = os.path.join(root, "app.log")
        self.sock = os.path.join(self.tmp, f"ns-dev-{os.getuid()}", "promptscope.sock")
        self.process = None

    def env(self):
        return {
            "HOME": self.home, "TMPDIR": self.tmp, "PATH": "/usr/bin:/bin:/opt/homebrew/bin",
            "NS_DEVTOOLS": "1", "NS_DEV_QUIET": "1", "RUST_BACKTRACE": "1",
            # No request may leave the machine.
            "HTTPS_PROXY": "http://127.0.0.1:9", "HTTP_PROXY": "http://127.0.0.1:9",
        }

    def start(self):
        os.makedirs(self.tmp, exist_ok=True)
        if os.path.exists(self.sock):
            os.remove(self.sock)
        with open(self.log, "ab") as log:
            self.process = subprocess.Popen([self.binary], env=self.env(), stdout=log, stderr=log)
        self.wait(lambda: os.path.exists(self.sock), "the control socket")
        self.wait(lambda: not self.send("state")["busy"], "the first scan")

    def stop(self):
        if self.process:
            self.process.terminate()
            try:
                self.process.wait(10)
            except subprocess.TimeoutExpired:
                self.process.kill()
            self.process = None

    def wait(self, check, what, limit=30.0):
        end = time.time() + limit
        while time.time() < end:
            if self.process and self.process.poll() is not None:
                raise AssertionError(f"the app exited with {self.process.returncode} waiting for {what}")
            try:
                if check():
                    return
            except OSError:
                pass
            time.sleep(0.1)
        raise AssertionError(f"timed out waiting for {what}")

    def send(self, cmd, **args):
        with socket.socket(socket.AF_UNIX) as link:
            link.settimeout(70)
            link.connect(self.sock)
            link.sendall(json.dumps(dict(args, cmd=cmd)).encode() + b"\n")
            data = b""
            while not data.endswith(b"\n"):
                chunk = link.recv(65536)
                if not chunk:
                    break
                data += chunk
        reply = json.loads(data)
        if not reply.get("ok"):
            raise AssertionError(f"{cmd}: {reply.get('error')}")
        return reply.get("result")

    def settle(self, seconds=0.6):
        time.sleep(seconds)

    def shot(self, path):
        self.settle()
        self.send("screenshot", path=path)
        return path

    def click(self, x, y, **args):
        self.send("mouse", kind="click", x=x, y=y, **args)
        self.settle(0.3)

    def key(self, key, **args):
        self.send("key", key=key, **args)
        self.settle(0.05)
