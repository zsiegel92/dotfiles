#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["pyte==0.8.2"]
# ///
"""Regression checks for picker profiling when no picker opens."""

import os
from pathlib import Path
import runpy
import tempfile


profiler = runpy.run_path(str(Path(__file__).resolve().parents[2] / "profile_pickers"))
run_interactive = profiler["run_interactive"]
summarize_runs = profiler["summarize_runs"]

with tempfile.TemporaryDirectory() as tmp:
    empty = run_interactive(["sh", "-c", "exit 0"], Path(tmp), dict(os.environ), ("files>",), 2, 0.1)
    error = run_interactive(["sh", "-c", "exit 7"], Path(tmp), dict(os.environ), ("files>",), 2, 0.1)

assert empty["status"] == "empty" and empty["elapsed_ms"] is not None
assert error["status"] == "error" and error["exit_code"] == 7
assert summarize_runs("interactive", [empty])["status"] == "empty"
ready = {"status": "ok", "ready_ms": 10, "settled_ms": 20, "quit_ms": 5}
assert summarize_runs("interactive", [empty, ready])["status"] == "ok"
assert summarize_runs("interactive", [error, ready])["status"] == "error"
print("PASS profiler early-exit and aggregation checks")
