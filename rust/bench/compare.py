#!/usr/bin/env python3
"""Run the same hook events through 0.5.1 (Python) and the Rust build, and compare replies, state and log.

A smoke test of the foundation only; the full comparison is the parity suite.
Usage: python3 rust/bench/compare.py [path/to/roguestop]
"""
import json, os, pathlib, re, subprocess, sys, tempfile

ROOT = pathlib.Path(__file__).resolve().parents[2]
RUST = sys.argv[1] if len(sys.argv) > 1 else str(ROOT / "rust/target/release" / ("roguestop" + (".exe" if os.name == "nt" else "")))
FLAG = "--dangerously-" + "skip-permissions"
POLICY = "custom_rules:\n  - id: no_customers\n    pattern: 'customers$'\n    severity: high\n    message: Touches the customers table\nunattended: no\n"


def event(tool, args, **more):
    return {"hook_event_name": "PreToolUse", "tool_name": tool, "tool_input": args, "session_id": "s/1", **more}


EVENTS = [
    event("Bash", {"command": "echo hello"}),
    event("Bash", {"command": "claude " + FLAG}),
    event("Bash", {"command": "claude " + FLAG + " -p 'café 🎉'"}),
    event("Read", {"file_path": "notes.txt", "n": 1.5, "big": 10**30, "deep": [[None, True]]}),
    event("Bash", {"command": "psql -c 'select * from customers'", "description": "API_KEY=abcd1234efgh"}),
    event("Bash", {"command": "cat customers"}),
]


def run(command, env_extra, unattended):
    with tempfile.TemporaryDirectory() as tmp:
        home, work = pathlib.Path(tmp, "home"), pathlib.Path(tmp, "work")
        home.mkdir(), work.mkdir()
        env = {k: v for k, v in os.environ.items() if not k.startswith(("ROGUESTOP", "AGENTGUARD", "CLAUDE"))}
        env.update(HOME=str(tmp), USERPROFILE=str(tmp), ROGUESTOP_HOME=str(home), **env_extra)
        if unattended:
            env["ROGUESTOP_UNATTENDED"] = "1"
        (home / "policy.yaml").write_text(POLICY, encoding="utf-8")
        replies = []
        for ev in EVENTS:
            out = subprocess.run(command, input=json.dumps({**ev, "cwd": str(work)}).encode(), capture_output=True, env=env, timeout=30)
            # Allow codes are not ported yet (WORKLIST.md, W9): leave that line out of the comparison.
            reply = re.sub(r"\\n\\nDon't ask again: [^\"]*", "", out.stdout.decode().strip())
            replies.append((out.returncode, reply))
        state = json.loads((home / "state/s_1.json").read_text())
        for key in ("tool_times",):
            state[key] = {k: len(v) for k, v in state[key].items()}
        log = [json.loads(line) for line in (home / "audit.jsonl").read_text().splitlines()]
        sys.path.insert(0, str(ROOT / "src"))
        from roguestop.audit import AuditLog
        chain = AuditLog(home / "audit.jsonl").verify()
        for record in log:
            for key in ("ts", "prev", "hash", "undo"):
                record.pop(key, None)
        return replies, state, log, chain[0]


def main():
    failed = 0
    for unattended in (False, True):
        py = run([sys.executable, str(ROOT / "hooks/roguestop_hook.py")], {}, unattended)
        rs = run([RUST, "hook", "claude-code"], {}, unattended)
        for name, a, b in zip(("replies", "state", "log", "python verifies the chain"), py, rs):
            if name == "log":
                a = [{k: v for k, v in r.items()} for r in a]
            same = a == b
            failed += not same
            print(f"unattended={int(unattended)} {name}: {'same' if same else 'DIFFERENT'}")
            if not same:
                for x, y in zip(a, b) if isinstance(a, (list, tuple)) else [(a, b)]:
                    if x != y:
                        print("  python:", json.dumps(x)[:600], "\n  rust:  ", json.dumps(y)[:600])
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
