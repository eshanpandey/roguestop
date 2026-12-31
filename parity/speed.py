"""How long each program takes to answer, by the check that fires.

    python parity/speed.py --ref roguestop --cand rust/target/release/roguestop

Times the whole process, start-up included, one at a time, on a sandbox made afresh for each timing.
"""

from __future__ import annotations

import argparse
import collections
import json
import statistics
import subprocess
import time

from common import HERE, Sandbox, command, events, load_cases, remove


def timed(case: dict, cmd: list[str], times: int) -> tuple[list[float], str]:
    """Milliseconds for the last PreToolUse or prompt of a case, and the decision."""
    out, said = [], ""
    for _ in range(times):
        box = Sandbox(case)
        event = next(iter(events(case, box)))[1]
        start = time.perf_counter()
        said = box.hook([*cmd, "hook", "claude-code"], event)["d"]
        out.append((time.perf_counter() - start) * 1000)
        remove(box.root)
    return out, said


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--ref", required=True, help="0.5.1's program, without arguments")
    p.add_argument("--cand", required=True)
    p.add_argument("--per-check", type=int, default=8, help="cases per check")
    p.add_argument("--times", type=int, default=5)
    a = p.parse_args()
    ref, cand = command(a.ref), command(a.cand)

    recorded = {}
    for f in (HERE / "expected").glob("*.jsonl"):
        for line in f.read_text(encoding="utf-8").splitlines():
            r = json.loads(line)
            recorded[r["id"]] = r
    picked: dict[str, list[dict]] = collections.defaultdict(list)
    for case in load_cases():
        if len(case["steps"]) != 1 or "tool" not in case["steps"][0] or case["id"] not in recorded:
            continue
        rules = {r[0] for s in recorded[case["id"]]["steps"] for rec in s["log"] for r in rec["rules"]}
        if len(rules) <= 1:
            picked[next(iter(rules), "(nothing fires)")].append(case)
    picked = {k: v[:: max(1, len(v) // a.per_check)][: a.per_check] for k, v in sorted(picked.items())}
    picked["(user's prompt)"] = [{"id": "speed-prompt", "steps": [{"prompt": "tidy up the build folder"}]}]

    def row(name, x, y, note=""):
        mx, my = statistics.median(x), statistics.median(y)
        print(f"{name:28} {mx:7.1f} {max(x):7.1f}   {my:7.1f} {max(y):7.1f}   {mx / my:5.1f}x {note}")

    print(f"{'check (milliseconds)':28} {'0.5.1':>7} {'worst':>7}   {'other':>7} {'worst':>7}   faster")
    for name, cmd in (("start-up (--version)", None),):
        both = []
        for prog in (ref, cand):
            took = []
            for _ in range(30):
                start = time.perf_counter()
                subprocess.run([*prog, "--version"], capture_output=True)
                took.append((time.perf_counter() - start) * 1000)
            both.append(took)
        row(name, *both)
    for check, cases in picked.items():
        x, y, same = [], [], 0
        for case in cases:
            t, d = timed(case, ref, a.times)
            u, e = timed(case, cand, a.times)
            x += t
            y += u
            same += d == e
        row(check, x, y, "" if same == len(cases) else f"(only {same} of {len(cases)} answer the same)")


if __name__ == "__main__":
    main()
