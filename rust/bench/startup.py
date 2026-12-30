#!/usr/bin/env python3
"""Time one Claude Code hook call, Python 0.5.1 against the Rust build.

Each run is a new process, as in real use. Usage: python3 rust/bench/startup.py [binary] [runs]
"""
import json, os, pathlib, platform, shutil, statistics, subprocess, sys, tempfile, time

ROOT = pathlib.Path(__file__).resolve().parents[2]
exe = ".exe" if os.name == "nt" else ""
RUST = sys.argv[1] if len(sys.argv) > 1 else str(ROOT / "rust/target/release" / ("roguestop" + exe))
RUNS = int(sys.argv[2]) if len(sys.argv) > 2 else 40

with tempfile.TemporaryDirectory() as tmp:
    env = {**os.environ, "ROGUESTOP_HOME": os.path.join(tmp, "home")}
    event = json.dumps({"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": {"command": "git status"},
                        "session_id": "bench", "cwd": tmp}).encode()
    commands = {
        "python 0.5.1 (plugin hook)": [sys.executable, str(ROOT / "hooks/roguestop_hook.py")],
        "rust": [RUST, "hook", "claude-code"],
        "rust, --version only (bare start)": [RUST, "--version"],
    }
    rows = []
    for name, command in commands.items():
        times = []
        for _ in range(RUNS + 3):
            start = time.perf_counter()
            subprocess.run(command, input=event, capture_output=True, env=env, check=True)
            times.append((time.perf_counter() - start) * 1000)
        times = sorted(times[3:])      # the first runs read files from disk
        rows.append((name, statistics.median(times), times[int(len(times) * 0.9)]))

lines = [f"### Hook time on {platform.system()} ({RUNS} runs)", "", "| | median | 90th percentile |", "|---|---|---|"]
lines += [f"| {name} | {med:.0f} ms | {p90:.0f} ms |" if med >= 10 else f"| {name} | {med:.1f} ms | {p90:.1f} ms |" for name, med, p90 in rows]
print("\n".join(lines))
if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
    with open(summary, "a", encoding="utf-8") as fh:
        fh.write("\n".join(lines) + "\n")
