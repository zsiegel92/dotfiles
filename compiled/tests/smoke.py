#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["pyte==0.8.2"]
# ///
"""Exercise the compiled CLI in a real PTY with an isolated Git fixture."""

import fcntl
import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import pty
import select
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time

import pyte


class Picker:
    def __init__(self, binary, root, *args, env=None):
        self.master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
        self.process = subprocess.Popen(
            [binary, *args],
            cwd=root,
            stdin=slave,
            stdout=slave,
            stderr=slave,
            env={**os.environ, "TERM": "xterm-256color", **(env or {})},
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

    def position(self, text):
        for y, line in enumerate(self.screen.display):
            x = line.find(text)
            if x >= 0:
                return x, y
        raise AssertionError(f"Missing {text!r} on screen")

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


class ProviderHandler(BaseHTTPRequestHandler):
    def do_GET(self):
        path = self.path.split("?", 1)[0]
        if path.endswith("/pulls") or path.endswith("/pulls/"):
            body = [{
                "number": 1,
                "title": "Feature A",
                "html_url": "https://github.test/project/repo/pull/1",
                "head": {"ref": "feature-a"},
                "base": {"ref": "main"},
                "user": {"login": "test"},
                "draft": False,
            }]
        elif "/merge_requests" in path and "/diffs" not in path and "/discussions" not in path:
            body = [{
                "iid": 2,
                "title": "Feature A",
                "web_url": "https://gitlab.test/project/repo/-/merge_requests/2",
                "source_branch": "feature-a",
                "target_branch": "main",
                "author": {"username": "test"},
                "draft": False,
            }]
        elif "/pull-requests" in path and path.rstrip("/").endswith("pull-requests"):
            body = {"values": [{
                "id": 7 if "state=OPEN" in self.path and "direction=" not in self.path else 42,
                "title": "Feature A",
                "fromRef": {"id": "refs/heads/feature-a", "displayId": "feature-a"},
                "toRef": {"displayId": "main"},
                "links": {"self": [{"href": "https://stash.test/projects/PROJECT/repos/repo/pull-requests/42"}]},
                "author": {"user": {"displayName": "Test"}},
            }]}
            if "direction=" not in self.path:
                body["values"][0]["id"] = 7
                body["values"][0]["links"]["self"][0]["href"] = (
                    "https://stash.test/projects/PROJECT/repos/repo/pull-requests/7"
                )
        else:
            self.send_error(404)
            return
        payload = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def log_message(self, format, *args):
        return


def start_provider_server():
    server = ThreadingHTTPServer(("127.0.0.1", 0), ProviderHandler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, f"http://127.0.0.1:{server.server_address[1]}"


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
    commit("sample.py", 'def example():\n    return "old"\n')
    commit("run-script", '#!/usr/bin/env python3\nprint("script")\n')
    commit("uv-script", '#!/usr/bin/env -S uv run --script\ndef script():\n    return "old uv"\n')
    commit("multiline.py", 'message = """\none\ntwo\nthree\nfour\nfive\nsix\nolder words\n"""\n')
    git("checkout", "-b", "feature-a")
    commit("a.txt", "alpha\n")
    git("checkout", "-b", "feature-b")
    commit("b.txt", "beta\n")
    assert run("gdn").splitlines() == ["a.txt", "b.txt"]
    git("checkout", "main")
    # Clean repositories have nothing to stage, and need no terminal.
    assert run("gsadd") == ""
    assert "git merge --no-edit feature-a" in run("restack-cmds", "--no-push")
    tree = run("gtree")
    assert tree == "* main\n└─ feature-a\n   └─ feature-b\n"
    linked = root / ".git" / "linked"
    git("worktree", "add", str(linked), "feature-b")
    assert "× feature-b" in run("gtree")
    linked_tree = subprocess.check_output([binary, "gtree"], cwd=linked).decode()
    assert "× main" in linked_tree and "* feature-b" in linked_tree
    git("worktree", "remove", str(linked))
    # Validate the clipboard integration without touching the real clipboard.
    clipboard = root / "clipboard"
    subprocess.run([binary, "gtreec"], cwd=root, check=True, env={
        **os.environ,
        "FZ_TEST_CLIPBOARD": str(clipboard),
    })
    assert clipboard.read_text() == tree
    clipboard.unlink()
    (root / "sample.py").write_text('def example():\n    return "new"\n')
    (root / "uv-script").write_text('#!/usr/bin/env -S uv run --script\ndef script():\n    return "new uv"\n')
    (root / "multiline.py").write_text('message = """\none\ntwo\nthree\nfour\nfive\nsix\nnewer words\n"""\n')
    (root / "base.txt").write_text("base\nnew content\n")
    (root / "scratch.txt").write_text("scratch\n")

    # Git cache settings must never cause the compiled status scan to shell out.
    mock_bin = root / ".git" / "mock-bin"
    mock_bin.mkdir()
    mock_git = mock_bin / "git"
    mock_git.write_text("#!/bin/sh\nexit 97\n")
    mock_git.chmod(0o755)
    git("config", "core.fsmonitor", "true")
    git("config", "core.untrackedCache", "true")
    output = subprocess.check_output([binary, "__bench", "HEAD..HEAD"], cwd=root, env={
        **os.environ, "PATH": str(mock_bin) + os.pathsep + os.environ["PATH"],
        "FZ_FSMONITOR": "1", "FZ_UNTRACKED_CACHE": "1",
    }).decode()
    assert "dirty_count\t5\n" in output
    git("config", "--unset", "core.fsmonitor")
    git("config", "--unset", "core.untrackedCache")

    with Picker(binary, root, "gscode") as picker:
        # Largest changes first, then alphabetical ties.
        picker.wait("preview · multiline.py")
        picker.wait("+")
        picker.wait("(")
        picker.send(b"\x1b[B")
        picker.wait("preview · sample.py")
        picker.send(b"\x1b\x1b[A")  # iTerm Option-Up: jump to first
        picker.wait("preview · multiline.py")
        picker.send(b"\x1b\x1b[B")  # iTerm Option-Down: jump to last
        picker.wait("preview · scratch.txt")
        picker.send(b"\x1b[1;3A")  # xterm Option-Up
        picker.wait("preview · multiline.py")
        picker.send(b"\x1b[1;9B")  # Meta/Super Option-Down
        picker.wait("preview · scratch.txt")
        (root / "refresh-test.txt").write_text("one\ntwo\nthree\nfour\nfive\n")
        picker.send(b"\x05")  # Ctrl-E: refresh
        picker.wait("refresh-test.txt")
        picker.send(b"\x0c")  # Ctrl-L: help
        picker.wait("Ctrl-E")
        picker.send(b"\x0c")
        picker.wait("files>")
        picker.send(b"\x03")
        picker.close()
        (root / "refresh-test.txt").unlink()

    with Picker(binary, root, "gbscode") as picker:
        picker.wait("dirty worktree")
        picker.send(b"\r")
        picker.wait("Working tree")
        picker.send(b"\x03")
        picker.wait("Branches")
        picker.send(b"\x03")
        picker.close()

    with Picker(binary, root, "gbs", "-s") as picker:
        picker.wait("branches>")
        picker.wait("preview")
        preview_x, preview_y = picker.position("preview")
        prompt_x, prompt_y = picker.position("branches>")
        assert preview_y > prompt_y
        picker.send(b"\x13")  # Ctrl-S: side-by-side panes
        deadline = time.monotonic() + 10
        while picker.position("preview")[0] < 20 and time.monotonic() < deadline:
            if select.select([picker.master], [], [], 0.1)[0]:
                picker.stream.feed(os.read(picker.master, 65536))
        assert picker.position("preview")[0] > 20
        picker.send(b"\x03")
        picker.close()

    with Picker(binary, root, "gbscode", "feature-a") as picker:
        picker.wait("feature-a")
        picker.send(b"\r")
        picker.wait("alpha")
        picker.send(b"\x03")
        picker.wait("Branches")
        picker.send(b"\x03")
        picker.close()
    assert git("branch", "--show-current") == "main"

    with Picker(binary, root, "gbscode", "--hide-legend", "--shortcuts") as picker:
        picker.wait("Ctrl-E")
        picker.send(b"\x0c")
        picker.wait("branches>")
        assert "ctrl-e: refresh" not in "\n".join(picker.screen.display)
        picker.send(b"\x16")
        picker.wait("ctrl-e: refresh")
        picker.send(b"\x03")
        picker.close()

    with Picker(binary, root, "gbs", "feature-a") as picker:
        picker.wait("feature-a")
        git("branch", "refresh-branch")
        picker.send(b"\x05")
        picker.send(b"\x15")
        picker.wait("refresh-branch")
        picker.send(b"\x03")
        picker.close()
        git("branch", "-D", "refresh-branch")

    # All hosting modes use the selected branch and honor a self-hosted base URL.
    git("remote", "add", "origin", "git@example.test:project/repo.git")
    provider_server, provider_url = start_provider_server()
    provider_bin = root / ".git" / "provider-bin"
    provider_bin.mkdir()
    log = root / ".git" / "provider.log"
    for name in ("open", "xdg-open"):
        script = provider_bin / name
        script.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$FZ_TEST_PROVIDER_LOG"\n')
        script.chmod(0o755)
    for provider, expected in (
        ("github", ["https://github.test/project/repo/pull/1"]),
        ("gitlab", ["https://gitlab.test/project/repo/-/merge_requests/2"]),
        ("stash", ["https://stash.test/projects/PROJECT/repos/repo/pull-requests/42"]),
    ):
        log.unlink(missing_ok=True)
        env = {
            "PATH": str(provider_bin) + os.pathsep + os.environ["PATH"],
            "FZ_PR_PROVIDER": provider,
            "FZ_TEST_PROVIDER_LOG": str(log),
            "FZ_GITHUB_URL": provider_url,
            "FZ_GITLAB_URL": provider_url,
            "FZ_STASH_URL": provider_url,
            "FZ_STASH_PROJECT": "PROJECT",
            "FZ_STASH_REPO": "repo",
            "FZ_STASH_TOKEN": "",
            "GH_TOKEN": "",
            "GITHUB_TOKEN": "",
            "GITLAB_TOKEN": "",
        }
        with Picker(binary, root, "gbscode", "feature-a", env=env) as picker:
            picker.wait("feature-a")
            picker.send(b"\x17")
            deadline = time.monotonic() + 5
            while not log.exists() and time.monotonic() < deadline:
                if select.select([picker.master], [], [], 0.02)[0]:
                    picker.stream.feed(os.read(picker.master, 65536))
            assert log.exists(), (provider, "\n".join(picker.screen.display))
            assert log.read_text().splitlines() == expected
            picker.send(b"\x03")
            picker.close()
    provider_server.shutdown()

    with Picker(binary, root, "gscode", "base") as picker:
        picker.wait("new content")
        picker.send(b"\x17")  # Ctrl-W
        picker.wait("content")
        picker.send(b"new content")
        picker.wait("base.txt")
        picker.send(b"\x03")
        picker.close()

    with Picker(binary, root, "gscode", "sample.py") as picker:
        picker.wait('return "new"')
        prompt_x, prompt_y = picker.position("files>")
        preview_x, preview_y = picker.position("preview · sample.py")
        assert preview_x > prompt_x and preview_y < prompt_y
        x, y = picker.position('return "new"')
        keyword = picker.screen.buffer[y][x]
        string = picker.screen.buffer[y][x + len('return "')]
        assert keyword.fg != string.fg
        assert keyword.bg != string.bg and keyword.bg != "default"
        x, y = picker.position("(M) sample.py")
        assert picker.screen.buffer[y][x + 1].fg != picker.screen.buffer[y][x + 4].fg
        picker.send(b"\x15")  # Ctrl-U: clear the filename query
        picker.send(b"smp")
        picker.wait("files> smp")
        picker.wait("(M) sample.py")
        x, y = picker.position("(M) sample.py")
        matched = picker.screen.buffer[y][x + 4]
        skipped = picker.screen.buffer[y][x + 5]
        assert matched.fg != skipped.fg
        picker.send(b"\x15")
        picker.send(b"sample.py")
        picker.wait('return "new"')
        x, y = picker.position("enter: code")
        assert picker.screen.buffer[y][x].fg != picker.screen.buffer[y][x + len("enter: ")].fg
        x, y = picker.position('return "old"')
        assert picker.screen.buffer[y][x].bg != keyword.bg

        picker.send(b"\x13")  # Ctrl-S: stacked picker, default side-by-side diff
        picker.wait("side-by-side · sample.py")
        preview_x, preview_y = picker.position("side-by-side · sample.py")
        assert preview_x >= prompt_x and preview_x < prompt_x + 5 and preview_y > prompt_y
        picker.wait('return "new"')
        x, y = picker.position('return "new"')
        assert picker.screen.buffer[y][x].fg == keyword.fg
        assert picker.screen.buffer[y][x + len('return "')].fg == string.fg
        picker.send(b"\x12")  # Ctrl-R: invert diff style, keep stacked picker
        picker.wait("preview · sample.py")
        preview_x, preview_y = picker.position("preview · sample.py")
        assert preview_y > prompt_y
        picker.send(b"\x13")  # Ctrl-S: beside picker, keep inverted side-by-side diff
        picker.wait("side-by-side · sample.py")
        deadline = time.monotonic() + 10
        while picker.position("side-by-side · sample.py")[0] < 20 and time.monotonic() < deadline:
            if select.select([picker.master], [], [], 0.1)[0]:
                picker.stream.feed(os.read(picker.master, 65536))
        assert picker.position("side-by-side · sample.py")[0] > 20
        picker.send(b"\x10")  # Ctrl-P: syntax-highlighted current file
        picker.wait("file · sample.py")
        picker.wait('    2      return "new"')
        x, y = picker.position('return "new"')
        assert picker.screen.buffer[y][x].fg != picker.screen.buffer[y][x + len('return "')].fg
        assert picker.screen.buffer[y][x].bg == "default"
        picker.send(b"\x03")
        picker.close()

    with Picker(binary, root, "gscode", "--layout=top", "multiline.py") as picker:
        picker.wait("newer words")
        picker.wait("side-by-side · multiline.py")
        assert picker.position("side-by-side · multiline.py")[1] > picker.position("files>")[1]
        x, y = picker.position("newer words")
        # The opening triple quote is outside the hunk. The token should
        # retain the same color as the string in sample.py's return statement.
        assert picker.screen.buffer[y][x].fg == string.fg
        picker.send(b"\x03")
        picker.close()

    # Extensionless UV scripts need Python syntax in either layout, even if
    # the shebang is outside the displayed hunk.
    with Picker(binary, root, "gscode", "^uv-script$") as picker:
        picker.wait('return "new uv"')
        x, y = picker.position('return "new uv"')
        assert picker.screen.buffer[y][x].fg == keyword.fg
        assert picker.screen.buffer[y][x + len('return "')].fg == string.fg
        picker.send(b"\x13")
        picker.wait("side-by-side · uv-script")
        picker.wait('return "new uv"')
        x, y = picker.position('return "new uv"')
        assert picker.screen.buffer[y][x].fg == keyword.fg
        assert picker.screen.buffer[y][x + len('return "')].fg == string.fg
        picker.send(b"\x13")
        picker.wait("preview · uv-script")
        picker.wait('return "new uv"')
        x, y = picker.position('return "new uv"')
        assert picker.screen.buffer[y][x].fg == keyword.fg
        assert picker.screen.buffer[y][x + len('return "')].fg == string.fg
        picker.send(b"\x03")
        picker.close()

    with Picker(binary, root, "gsadd", "scratch") as picker:
        picker.wait("scratch.txt")
        picker.send(b"\t")
        picker.send(b"\r")
        picker.close()
    assert git("diff", "--cached", "--name-only") == "scratch.txt"

    linked = root / ".git" / "detach-linked"
    git("worktree", "add", str(linked), "feature-b")
    with Picker(binary, root, "detach_worktree", "feature-b") as picker:
        picker.wait("feature-b")
        picker.wait("branch")
        picker.send(b"\t")
        picker.send(b"\r")
        picker.close()
    detached = git("-C", str(linked), "rev-parse", "--abbrev-ref", "HEAD")
    assert detached == "HEAD"
    git("worktree", "remove", "--force", str(linked))

    with Picker(binary, root, "fze") as picker:
        picker.wait("shallow · name")
        picker.send(b"\x13")
        picker.wait("shallow · modified")
        picker.wait("base.txt")
        picker.send(b"\x13")
        picker.wait("shallow · added")
        picker.send(b"\x1b")  # Esc: go up past the starting folder
        picker.wait("files>")
        picker.send(b"\x03")
        picker.close()

    with Picker(binary, root, "fze", "sample.py") as picker:
        picker.wait("sample.py")
        picker.wait('return "new"')
        picker.send(b"\x03")
        picker.close()

    with Picker(binary, root, "fze", "--ref", "feature-b") as picker:
        picker.wait("b.txt")
        picker.send(b"b.txt")
        picker.wait("beta")
        picker.send(b"\x03")
        picker.close()

    with Picker(binary, root, "fze", "--ref", "main") as picker:
        picker.wait("sample.py")
        picker.send(b"sample.py")
        picker.wait('return "old"')
        x, y = picker.position('return "old"')
        assert picker.screen.buffer[y][x].fg != picker.screen.buffer[y][x + len('return "')].fg
        picker.send(b"\x03")
        picker.close()

    with Picker(binary, root, "fze", "--ref", "main") as picker:
        picker.wait("run-script")
        picker.send(b"run-script")
        picker.wait('print("script")')
        x, y = picker.position('print("script")')
        assert picker.screen.buffer[y][x].fg != picker.screen.buffer[y][x + len('print("')].fg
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

    # Scroll a real diff and verify all VS Code launches carry the visible
    # line number in both layouts.
    name = "long source.txt"
    commit(name, "".join(f"old line {i}\n" for i in range(1, 151)))
    (root / name).write_text("".join(f"new line {i}\n" for i in range(1, 151)))
    editor_bin = root / ".git" / "editor-bin"
    editor_bin.mkdir()
    editor_log = root / ".git" / "editor.log"
    mock_code = editor_bin / "code"
    mock_code.write_text(
        '#!/bin/sh\n'
        'printf "%s\\n" "$@" > "$FZ_TEST_EDITOR_LOG"\n'
    )
    mock_code.chmod(0o755)
    for side, key in (
        (False, b"\r"),
        (True, b"\x1b\r"),
        (False, b"\x04"),
        (True, b"\x04"),
    ):
        editor_log.unlink(missing_ok=True)
        env = {
            "PATH": str(editor_bin) + os.pathsep + os.environ["PATH"],
            "FZ_TEST_EDITOR_LOG": str(editor_log),
        }
        args = ["gscode", "--layout=left", name]
        if side:
            args.insert(1, "-s")
        with Picker(binary, root, *args, env=env) as picker:
            picker.wait("old line 1")
            picker.send(b"\x1b[6~")  # Page Down, 15 physical lines
            deadline = time.monotonic() + 5
            while "old line 13" not in picker.screen.display[1] and time.monotonic() < deadline:
                if select.select([picker.master], [], [], 0.05)[0]:
                    picker.stream.feed(os.read(picker.master, 65536))
            assert "old line 13" in picker.screen.display[1], "\n".join(picker.screen.display)
            picker.send(key)
            deadline = time.monotonic() + 5
            while not editor_log.exists() and time.monotonic() < deadline:
                if select.select([picker.master], [], [], 0.05)[0]:
                    picker.stream.feed(os.read(picker.master, 65536))
            args = editor_log.read_text().splitlines()
            if key != b"\x04":
                assert args[0] == "--goto" and args[1].endswith(f"/{name}:13:1"), args
            else:
                assert args[:2] == ["--diff", "--goto"], args
                assert all(arg.endswith(f"/{name}:13:1") for arg in args[2:]), args
            picker.send(b"\x03")
            picker.close()

    git("remote", "remove", "origin")
    git("remote", "add", "origin", "https://stash.test/scm/PROJECT/repo.git")
    pr_server, pr_url = start_provider_server()
    with Picker(binary, root, "fzpr", env={
        "FZ_PR_PROVIDER": "stash",
        "FZ_STASH_URL": pr_url,
        "FZ_STASH_PROJECT": "PROJECT",
        "FZ_STASH_REPO": "repo",
    }) as picker:
        picker.wait("Feature A")
        picker.wait("feature-a")
        picker.send(b"\x03")
        picker.close()
    pr_server.shutdown()


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else (
        Path(__file__).resolve().parents[1] / "target" / "debug" / "fz"
    )
    with tempfile.TemporaryDirectory(prefix="fz-smoke-") as tmp:
        exercise(binary, Path(tmp))
    print("PASS compiled commands and UI layout/highlighting checks")
