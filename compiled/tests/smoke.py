#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["pyte==0.8.2"]
# ///
"""Exercise the compiled CLI in a real PTY with an isolated Git fixture."""

import fcntl
import json
import shlex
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
    mock_bin = root / "mock-bin"
    mock_bin.mkdir()
    mock = mock_bin / "pbcopy"
    mock.write_text('#!/bin/sh\ncat > "$FZ_TEST_CLIPBOARD"\n')
    mock.chmod(0o755)
    clipboard = root / "clipboard"
    subprocess.run([binary, "gtreec"], cwd=root, check=True, env={
        **os.environ, "PATH": str(mock_bin) + os.pathsep + os.environ["PATH"],
        "FZ_TEST_CLIPBOARD": str(clipboard),
    })
    assert clipboard.read_text() == tree
    clipboard.unlink()
    mock.unlink()
    mock_bin.rmdir()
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
    provider_bin = root / ".git" / "provider-bin"
    provider_bin.mkdir()
    log = root / ".git" / "provider.log"
    for name in ("gh", "glab", "open", "xdg-open"):
        script = provider_bin / name
        script.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$FZ_TEST_PROVIDER_LOG"\n')
        script.chmod(0o755)
    script = provider_bin / "curl"
    response = {"values": [{
        "fromRef": {"id": "refs/heads/feature-a"},
        "links": {"self": [{"href": "https://stash.test/projects/PROJECT/repos/repo/pull-requests/42"}]},
    }]}
    script.write_text(
        '#!/bin/sh\nprintf "%s\\n" "$@" > "$FZ_TEST_PROVIDER_LOG.api"\n'
        + "printf '%s' " + shlex.quote(json.dumps(response)) + "\n"
    )
    script.chmod(0o755)
    for provider, expected in (
        ("github", ["pr", "view", "feature-a", "--web", "--repo", "github.test/project/repo"]),
        ("gitlab", ["mr", "view", "feature-a", "--web", "--repo", "https://gitlab.test/project/repo"]),
        ("stash", ["https://stash.test/projects/PROJECT/repos/repo/pull-requests/42"]),
    ):
        log.unlink(missing_ok=True)
        env = {
            "PATH": str(provider_bin) + os.pathsep + os.environ["PATH"],
            "FZ_PR_PROVIDER": provider,
            "FZ_TEST_PROVIDER_LOG": str(log),
            "FZ_GITHUB_URL": "https://github.test",
            "FZ_GITLAB_URL": "https://gitlab.test",
            "FZ_STASH_URL": "https://stash.test",
            "FZ_STASH_PROJECT": "PROJECT",
            "FZ_STASH_REPO": "repo",
            "FZ_STASH_TOKEN": "",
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

        picker.send(b"\x13")  # Ctrl-S: side-by-side, top picker
        picker.wait("side-by-side · sample.py")
        preview_x, preview_y = picker.position("side-by-side · sample.py")
        assert preview_x >= prompt_x and preview_x < prompt_x + 5 and preview_y > prompt_y
        picker.wait('return "new"')
        x, y = picker.position('return "new"')
        assert picker.screen.buffer[y][x].fg == keyword.fg
        assert picker.screen.buffer[y][x + len('return "')].fg == string.fg
        picker.send(b"\x12")  # Ctrl-R: move selector beside the preview
        # Use a distinct expected coordinate to avoid matching the old frame.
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
        assert picker.position("preview · multiline.py")[1] > picker.position("files>")[1]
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

    with Picker(binary, root, "fze") as picker:
        picker.wait("shallow · name")
        picker.send(b"\x13")
        picker.wait("shallow · modified")
        picker.wait("base.txt")
        picker.send(b"\x13")
        picker.wait("shallow · added")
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


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else (
        Path(__file__).resolve().parents[1] / "target" / "debug" / "fz"
    )
    with tempfile.TemporaryDirectory(prefix="fz-smoke-") as tmp:
        exercise(binary, Path(tmp))
    print("PASS all ten compiled commands and UI layout/highlighting checks")
