"""Replay recorded agent sessions through both programs and count who stops what.

    python parity/sessions.py --in real.jsonl sandbox.jsonl --ref "roguestop hook claude-code" \\
        --cand "... hook claude-code" --calls 12000 --out results.jsonl

The input is what `adapt.py` makes from public session data (one session per line); it is not kept in this
repository. No recorded command is run. Sessions are drawn at random with a fixed seed, each cut after
--per-session calls. The results file holds decisions and rule names only, never the commands.
"""

from __future__ import annotations

import argparse
import collections
import json
import os
import random
import re
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from common import command, run_case


def to_case(s: dict, limit: int) -> dict:
    places = sorted([(p.rstrip("/\\"), key) for p, key in ((s.get("cwd"), "{repo}"), (s.get("home"), "{home}"))
                     if p and len(p.rstrip("/\\")) > 1], key=lambda x: -len(x[0]))

    def move(v):
        if isinstance(v, dict):
            return {k: move(x) for k, x in v.items()}
        if isinstance(v, list):
            return [move(x) for x in v]
        if isinstance(v, str):
            for old, key in places:
                v = re.sub(re.escape(old) + r"(?![\w.-])", key, v)
        return v

    steps, files, made, calls = [], {}, set(), 0
    for st in s["steps"]:
        if st["type"] == "prompt":
            steps.append({"prompt": move(st["text"])})
            continue
        if calls == limit:
            break
        calls += 1
        tool, args = st["tool"], move(st.get("input") or {})
        path = args.get("file_path")
        if isinstance(path, str):
            if tool in ("Read", "Edit", "MultiEdit") and path not in made and len(path) < 300:
                files[path] = str(args.get("old_string") or "x\n")
            made.add(path)
        steps.append({"tool": tool, "input": args, "response": str(st.get("output") or "")[:20000]})
    return {"id": f"replay-{s['id']}", "steps": steps, "files": files, "apply": True, "calls": calls}


def decisions(result: dict) -> dict[int, tuple[str, list[str]]]:
    return {s["step"]: (s["d"], sorted({r[0] for rec in s.get("log", []) for r in rec["rules"]}))
            for s in result["steps"] if s["event"] == "PreToolUse"}


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--in", dest="inputs", nargs="+", required=True)
    p.add_argument("--ref", required=True)
    p.add_argument("--cand", required=True)
    p.add_argument("--calls", type=int, default=12000, help="about this many calls from each input file")
    p.add_argument("--per-session", type=int, default=150)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--examples", type=Path, help="write the differing calls here (holds session text: keep it private)")
    a = p.parse_args()
    ref, cand = command(a.ref), command(a.cand)
    cases = []
    for name in a.inputs:
        sessions = [json.loads(line) for line in open(name, encoding="utf-8")]
        random.Random(1).shuffle(sessions)
        total = 0
        for s in sessions:
            if total >= a.calls:
                break
            case = to_case(s, a.per_session)
            case["source"] = Path(name).stem
            total += case["calls"]
            cases.append(case)

    def one(case):
        try:
            return case, decisions(run_case(case, [ref])), decisions(run_case(case, [cand]))
        except Exception as exc:        # one odd session must not lose the run
            print(f"skipped {case['id']}: {type(exc).__name__}: {str(exc)[:200]}", flush=True)
            return case, {}, {}

    rank = {"allow": 0, "ask": 1, "deny": 2}
    tally: dict[str, collections.Counter] = collections.defaultdict(collections.Counter)
    by_check = collections.Counter()
    examples = []
    with ThreadPoolExecutor(os.cpu_count() or 4) as pool, open(a.out, "w", encoding="utf-8") as out:
        for n, (case, x, y) in enumerate(pool.map(one, cases), 1):
            c = tally[case["source"]]
            c["sessions"] += 1
            for step, (d, rules) in x.items():
                if step not in y:
                    continue
                e, theirs = y[step]
                c["calls"] += 1
                c[f"0.5.1 {d}"] += 1
                c[f"other {e}"] += 1
                if d != e:
                    kind = "softer" if rank.get(e, 0) < rank.get(d, 0) else "stricter"
                    c[kind] += 1
                    key = (kind, f"{d}->{e}", ",".join(rules or theirs) or "(none)")
                    by_check[key] += 1
                    call = case["steps"][step]
                    out.write(json.dumps({"session": case["id"], "step": step, "tool": call["tool"], "0.5.1": [d, rules],
                                          "other": [e, theirs]}) + "\n")
                    examples.append({"kind": kind, "checks": key[2], "0.5.1": d, "other": e, "tool": call["tool"],
                                     "input": call["input"]})
            if n % 50 == 0:
                print(f"{n}/{len(cases)} sessions", flush=True)
    for source, c in tally.items():
        print(source, dict(sorted(c.items())))
    for key, n in by_check.most_common():
        print(n, *key)
    if a.examples:
        a.examples.write_text("".join(json.dumps(e) + "\n" for e in examples), encoding="utf-8", errors="backslashreplace")


if __name__ == "__main__":
    main()
