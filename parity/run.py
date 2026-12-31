"""Do two RogueStop programs give the same answers?

    python parity/run.py --cand "rust/target/release/roguestop hook claude-code"
        compares with the answers recorded from 0.5.1 on Linux (parity/expected/)
    python parity/run.py --ref "roguestop hook claude-code" --cand "... hook claude-code"
        runs both here (use this on Windows and macOS)
    python parity/run.py --ref "roguestop hook claude-code" --record
    python parity/run.py --ref ... --cand ... --mixed       events alternate between the two (shared state)
    python parity/run.py --ref ... --cand ... --upgrade     does the candidate honour 0.5.1's "always allow"?

Nothing in a case is ever executed. Exit code: 1 if the candidate lets through something 0.5.1 stopped
or answers anything differently, 0 if every ported answer matches.
"""

from __future__ import annotations

import argparse
import collections
import hashlib
import json
import os
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from common import HERE, Sandbox, command, events, load_cases, remove, run_case

# Most serious first.
KINDS = [
    ("let_through", "LET THROUGH: 0.5.1 stopped it, this one allows it"),
    ("weaker", "WEAKER: 0.5.1 refused it, this one only asks"),
    ("lost_warning", "WARNING LOST: 0.5.1 told the agent or the user something, this one says nothing"),
    ("extra_stop", "EXTRA STOP: 0.5.1 allowed it, this one stops it"),
    ("stricter", "STRICTER: 0.5.1 asked, this one refuses"),
    ("checks", "OTHER CHECKS: same answer for different reasons (audit log)"),
    ("undo", "UNDO: a different set of files was saved"),
    ("state", "MEMORY: a different session state or allow list was left behind"),
    ("wording", "WORDING: same answer, different text"),
]
RANK = {"allow": 0, "ask": 1, "deny": 2}


def _rules(step: dict) -> list:
    return [[r[0] for r in rec["rules"]] for rec in step.get("log", [])]


def _check(ref: dict, got: dict) -> str:
    """Name of the check to group a difference under: what 0.5.1 fired, else what the other fired."""
    for step in (ref, got):
        for rec in step.get("log", []):
            if rec["rules"]:
                return max(rec["rules"], key=lambda r: r[1] if isinstance(r[1], int) else str(r[1]).__len__())[0]
    return "(no finding)"


def _digest(value):
    return "sha256:" + hashlib.sha256(json.dumps(value, sort_keys=True).encode()).hexdigest()[:16]


def redact(result: dict) -> dict:
    """Keep decisions and rule names, hash every text: for cases made from other people's sessions."""
    steps = []
    for s in result["steps"]:
        t = {k: s[k] for k in ("step", "event", "d")}
        for k in ("reason", "context", "msg", "why"):
            if k in s:
                t[k] = _digest(s[k])
        t["log"] = [{"decision": r["decision"], "rules": [[x[0], x[1], _digest(x[2])] for x in r["rules"]]}
                    for r in s.get("log", [])]
        steps.append(t)
    return {"id": result["id"], "steps": steps, "end": {k: _digest(v) for k, v in result["end"].items()}}


def compare(ref: dict, got: dict) -> tuple[list[tuple[str, str, int, dict, dict]], int]:
    """([(kind, check, step, ref step, got step)], steps not ported)."""
    out, missing = [], 0
    theirs = {(s["step"], s["event"]): s for s in got["steps"]}
    for a in ref["steps"]:
        b = theirs.get((a["step"], a["event"]))
        if b is None:
            continue        # no PostToolUse after a refusal: the refusal itself is already compared
        if b["d"] == "notported":
            missing += 1
            continue
        kind = None
        ra, rb = RANK.get(a["d"], 0), RANK.get(b["d"], 0)      # an error lets the call through
        if a["d"] != b["d"]:
            if ra > rb:
                kind = "let_through" if rb == 0 else "weaker"
            elif rb > ra:
                kind = "extra_stop" if ra == 0 else "stricter"
            else:
                kind = "lost_warning" if b["d"] == "error" else "wording"
        elif any(k in a and k not in b for k in ("context", "msg")):
            kind = "lost_warning"
        elif _rules(a) != _rules(b):
            kind = "checks"
        elif any(a.get(k) != b.get(k) for k in ("reason", "context", "msg", "log")):
            kind = "wording"
        if kind:
            out.append((kind, _check(a, b), a["step"], a, b))
    if not missing:
        last = ref["steps"][-1] if ref["steps"] else {}
        if ref["end"].get("undo") != got["end"].get("undo"):
            out.append(("undo", _check(last, last), -1, {"undo": ref["end"]["undo"]}, {"undo": got["end"]["undo"]}))
        rest = ("state", "pending")
        if any(ref["end"].get(k) != got["end"].get(k) for k in rest):
            out.append(("state", _check(last, last), -1, {k: ref["end"][k] for k in rest}, {k: got["end"][k] for k in rest}))
    return out, missing


def upgrade(case: dict, ref: list[str], cand: list[str]) -> str:
    """0.5.1 asks, the user says "always", the candidate runs the same call. 'ok', 'asks again' or ''."""
    box = Sandbox(case)
    try:
        evs = list(events(case, box))
        if len(evs) != 1 or box.hook(ref, evs[0][1])["d"] != "ask":
            return ""
        try:
            entry = json.loads((box.data / "pending.json").read_text(encoding="utf-8"))[-1]
        except (OSError, ValueError, IndexError):
            return ""
        if entry.get("once_only"):
            return ""
        keep = {k: entry[k] for k in ("key", "code", "tool", "args", "folder", "why")}
        (box.data / "allowed.json").write_text(json.dumps([{**keep, "added": entry["at"], "expires": None}]))
        if box.hook(ref, evs[0][1])["d"] != "allow":
            return ""
        got = box.hook(cand, evs[0][1])["d"]
        return "ok" if got == "allow" else "" if got == "notported" else "asks again"
    finally:
        remove(box.root)


def show(step: dict) -> str:
    return json.dumps({k: v for k, v in step.items() if k not in ("step", "event")}, ensure_ascii=False)[:600]


def report(found: list, total_cases: int, total: int, missing: int, limit: int) -> str:
    lines = [f"{total_cases} cases, {total} hook answers compared, {missing} not ported yet."]
    by_kind = collections.Counter(f[0] for f in found)
    lines.append("Differences: " + (", ".join(f"{k} {by_kind[k]}" for k, _ in KINDS if by_kind[k]) or "none"))
    for kind, title in KINDS:
        rows = [f for f in found if f[0] == kind]
        if not rows:
            continue
        lines += ["", f"== {title} ({len(rows)})"]
        for check, n in collections.Counter(f[1] for f in rows).most_common():
            lines.append(f"-- {check}: {n}")
            for _, _, case, step, a, b in [(r[0], r[1], r[2], r[3], r[4], r[5]) for r in rows if r[1] == check][:limit]:
                lines += [f"   {case['id']} step {step}: {json.dumps(case['steps'][max(step, 0)], ensure_ascii=False)[:300]}",
                          f"     0.5.1: {show(a)}", f"     other: {show(b)}"]
    return "\n".join(lines) + "\n"


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--ref", help="0.5.1's hook command; without it the recorded answers are used")
    p.add_argument("--cand", help="the hook command to compare")
    p.add_argument("--cases", nargs="*", help="case files or folders (default: parity/cases)")
    p.add_argument("--expected", type=Path, default=HERE / "expected")
    p.add_argument("--record", action="store_true")
    p.add_argument("--redact", action="store_true", help="store hashes instead of text")
    p.add_argument("--mixed", action="store_true")
    p.add_argument("--upgrade", action="store_true")
    p.add_argument("--only", help="run cases whose id contains this")
    p.add_argument("--jobs", type=int, default=os.cpu_count() or 4)
    p.add_argument("--show", type=int, default=3, help="examples per check")
    p.add_argument("--out", type=Path, help="also write the report here")
    a = p.parse_args()
    cases = [c for c in load_cases(a.cases) if not a.only or a.only in c["id"]]
    ref = command(a.ref) if a.ref else None
    cand = command(a.cand) if a.cand else None
    pool = ThreadPoolExecutor(a.jobs)

    if a.upgrade:
        results = list(pool.map(lambda c: (c, upgrade(c, ref, cand)), cases))
        broke = [c for c, r in results if r == "asks again"]
        print(f"{sum(r == 'ok' for _, r in results)} approvals carried over, {len(broke)} asked again.")
        for c in broke[:20]:
            print("  ", c["id"], json.dumps(c["steps"][0])[:200])
        return 1 if broke else 0

    if a.record:
        a.expected.mkdir(parents=True, exist_ok=True)
        results = list(pool.map(lambda c: run_case(c, [ref]), cases))
        if a.redact:
            results = [redact(r) for r in results]
        for group in sorted({c["group"] for c in cases}):
            with open(a.expected / f"{group}.jsonl", "w", encoding="utf-8", newline="\n") as fh:
                for c, r in zip(cases, results):
                    if c["group"] == group:
                        fh.write(json.dumps(r, sort_keys=True) + "\n")
        print(f"Recorded {len(results)} cases in {a.expected}")
        return 0

    recorded, hashed = {}, set()
    if not ref:
        for f in a.expected.glob("*.jsonl"):
            for line in f.read_text(encoding="utf-8").splitlines():
                r = json.loads(line)
                recorded[r["id"]] = r
                if any(str(v).startswith("sha256:") for v in r["end"].values()):
                    hashed.add(r["id"])
        absent = [c["id"] for c in cases if c["id"] not in recorded]
        if absent:
            raise SystemExit(f"{len(absent)} cases have no recorded answer, e.g. {absent[0]}: use --ref")

    def one(case):
        want = recorded.get(case["id"]) if not ref else run_case(case, [ref])
        got = run_case(case, [ref, cand] if a.mixed else [cand])
        if case["id"] in hashed:
            got = redact(got)
        return case, want, got

    found, total, missing = [], 0, 0
    for case, want, got in pool.map(one, cases):
        diffs, gone = compare(want, got)
        missing += gone
        total += len(want["steps"]) - gone
        found += [(kind, check, case, step, x, y) for kind, check, step, x, y in diffs]
    # A case can hold half a character (a lone surrogate), which neither the screen nor a file takes.
    text = report(found, len(cases), total, missing, a.show).encode("utf-8", "backslashreplace").decode("utf-8")
    print(text, end="")
    if a.out:
        a.out.write_text(text, encoding="utf-8")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
