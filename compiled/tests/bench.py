#!/usr/bin/env python3
"""Read-only benchmark of committed diffs, dirty status and previews.

Run one executable at a time to avoid concurrent builds or benchmarks skewing
timings. Only aggregate numbers are printed; repository contents are not copied.
"""

import argparse
import json
from pathlib import Path
import statistics
import subprocess
import time


def benchmark(binary, repo, range_spec, runs):
    names = subprocess.check_output(
        ["git", "-C", repo, "diff", "--name-only", "-z", range_spec]
    ).decode(errors="surrogateescape").split("\0")
    suffixes = {".rs", ".py", ".ts", ".tsx", ".js", ".go", ".md", ".toml", ".json"}
    files = [
        name for name in names
        if Path(name).suffix in suffixes
        and (repo / name).is_file()
        and (repo / name).stat().st_size < 300_000
    ][:6]
    rows = []
    for _ in range(runs):
        started = time.perf_counter()
        result = subprocess.run(
            [binary, "__bench", range_spec, *files], cwd=repo,
            capture_output=True, text=True, check=True, timeout=60,
        )
        row = {key: float(value) for key, value in
               (line.split("\t") for line in result.stdout.splitlines())}
        row["total_ms"] = (time.perf_counter() - started) * 1000
        rows.append(row)
    return {
        "sample_files": len(files),
        **{name: round(statistics.median(row[name] for row in rows), 3)
           for name in rows[0]},
    }


if __name__ == "__main__":
    root = Path(__file__).resolve().parents[2]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("repositories", type=Path, nargs="*", default=[
        root, root.parent / "current-ai", root.parent / "groupthere",
    ])
    parser.add_argument("--range", default="HEAD~10..HEAD", dest="range_spec")
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    print(json.dumps({
        repo.name: benchmark(args.binary.resolve(), repo.resolve(), args.range_spec, args.runs)
        for repo in args.repositories if repo.exists()
    }, indent=2))
