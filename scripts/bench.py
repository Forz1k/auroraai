"""Measure new processes. Use --legacy with the interpreter from the old venv."""
import argparse
import csv
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
parser.add_argument("--legacy", type=Path, help="Path to a disposable legacy checkout")
parser.add_argument("--exe", type=Path, default=ROOT / "target/release/aurora-cli.exe")
parser.add_argument("--output", type=Path)
args = parser.parse_args()
name = "legacy" if args.legacy else "rust"
output = args.output or ROOT / "benchmarks/raw" / f"{name}-startup.csv"
output.parent.mkdir(parents=True, exist_ok=True)
cmd = [sys.executable, "-m", "aurora"] if args.legacy else [str(args.exe.resolve()), "--check"]
times = []
with tempfile.TemporaryDirectory() as home:
    os.environ.update(AURORA_HOME=home, AURORA_MODEL="qwen2.5:1.5b")
    os.chdir(args.legacy or ROOT)
    for i in range(11):
        start = time.perf_counter_ns()
        result = subprocess.run(cmd, capture_output=True, timeout=20)
        elapsed = (time.perf_counter_ns() - start) / 1e6
        result.check_returncode()
        if not args.legacy and not result.stdout.startswith(b"OK"):
            raise RuntimeError("Missing CLI diagnostic response")
        times.append(round(elapsed, 3))
with output.open("w", newline="", encoding="utf-8") as file:
    writer = csv.writer(file)
    writer.writerow(["run", "elapsed_ms", "exit"])
    writer.writerows((number, ms, 0) for number, ms in enumerate(times, 1))
print(f"{name}: first {times[0]} ms, warm median {statistics.median(times[1:]):.3f} ms")
