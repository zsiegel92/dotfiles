#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["pyte==0.8.2"]
# ///
"""Exercise the compiled CLI in a real PTY with an isolated Git fixture."""

import fcntl
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time

import pyte


class Picker:
    def __init__(self, binary, root, *args):
        self.master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
        self.process = subprocess.Popen(
            [binary, *args],
            cwd=root,
            stdin=slave,
            stdout=slave,
            stderr=slave,
            env={**os.environ, "TERM": "xterm-256color"},
        )
        os.close(slave)
        self.screen = pyte.Screen(120, 40)
        self.stream = pyte.ByteStream(self.screen)

    def wait(self, text):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            if text in "\n".join(self.screen.display):
                return
            if select.select([self.master], [], [], 0.1)[0]:
                self.stream.feed(os.read(self.master, 65536))
        raise AssertionError(f"Expected {text!r}\n" + "\n".join(self.screen.display))

    def send(self, data):
        os.write(self.master, data)

    def close(self):
        deadline = time.monotonic() + 5
        while self.process.poll() is None and time.monotonic() < deadline:
            if select.select([self.master], [], [], 0.1)[0]:
                try:
                    self.stream.feed(os.read(self.master, 65536))
                except OSError:
                    break
        assert self.process.poll() == 0, "\n".join(self.screen.display)

    def __enter__(self):
        return self

    def __exit__(self, exc_type, exc, traceback):
        if self.process.poll() is None:
            self.process.kill()
            self.process.wait()
        os.close(self.master)


def exercise(binary, root):
    def git(*args):
        return subprocess.check_output(
            ["git", "-C", root, *args], stderr=subprocess.DEVNULL
        ).decode().strip()

    def commit(name, content):
        (root / name).write_text(content)
        git("add", name)
        git("commit", "-m", name)

    def run(*args):
        return subprocess.check_output([binary, *args], cwd=root).decode()

    git("init", "-b", "main")
    git("config", "user.name", "Test")
    git("config", "user.email", "test@example.com")
    git("config", "commit.gpgsign", "false")
    git("config", "core.hooksPath", "/dev/null")
    commit("base.txt", "base\n")
    git("checkout", "-b", "feature-a")
    commit("a.txt", "alpha\n")
    git("checkout", "-b", "feature-b")
    commit("b.txt", "beta\n")
    assert run("gdn").splitlines() == ["a.txt", "b.txt"]
    git("checkout", "main")
    assert "git merge --no-edit feature-a" in run("restack-cmds", "--no-push")
    (root / "base.txt").write_text("base\nnew content\n")
    (root / "scratch.txt").write_text("scratch\n")

    with Picker(binary, root, "gbscode", "feature-a") as picker:
        picker.wait("feature-a")
        picker.send(b"\r")
        picker.wait("alpha")
        picker.send(b"\x03")
        picker.wait("Branches")
        picker.send(b"\x03")
        picker.close()
    assert git("branch", "--show-current") == "main"

    with Picker(binary, root, "gscode", "base") as picker:
        picker.wait("new content")
        picker.send(b"\x17")  # Ctrl-W
        picker.wait("content")
        picker.send(b"new content")
        picker.wait("base.txt")
        picker.send(b"\x03")
        picker.close()

    with Picker(binary, root, "gsadd", "scratch") as picker:
        picker.wait("scratch.txt")
        picker.send(b"\t")
        picker.send(b"\r")
        picker.close()
    assert git("diff", "--cached", "--name-only") == "scratch.txt"

    with Picker(binary, root, "fze", "--ref", "feature-b") as picker:
        picker.wait("b.txt")
        picker.send(b"b.txt")
        picker.wait("beta")
        picker.send(b"\x03")
        picker.close()

    with Picker(binary, root, "fzcommits", "base.txt") as picker:
        picker.wait("+base")
        picker.send(b"\x03")
        picker.close()

    with Picker(binary, root, "gbs", "feature-a") as picker:
        picker.wait("feature-a")
        picker.send(b"\r")
        picker.close()
    assert git("branch", "--show-current") == "feature-a"

    with Picker(binary, root, "fzcommits", "base.txt", "--checkout") as picker:
        picker.wait("+base")
        picker.send(b"\r")
        picker.wait("refusing to overwrite")
        picker.send(b"\x03")
        picker.close()
    assert (root / "base.txt").read_text() == "base\nnew content\n"


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else (
        Path(__file__).resolve().parents[1] / "target" / "debug" / "fz"
    )
    with tempfile.TemporaryDirectory(prefix="fz-smoke-") as tmp:
        exercise(binary, Path(tmp))
    print("PASS all eight compiled commands")
