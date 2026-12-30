"""Run every case against one tool and count what comes back.

    python run.py --tool py051 [--bin roguestop] [--only NAME] [--json out.json]
    python run.py --tool rust --bin path/to/roguestop
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import cases
import fixture
import tools

GIT_KEYS = ("repository", "HEAD", "branches", "stash", "fsck")


def make(root: Path, case: dict) -> tuple[Path, Path]:
    project, outside = root / "project", root / "outside"
    fixture.build(project, outside)
    for rel, text in case["scripts"].items():
        fixture.write(project, rel, text)
    if case["extra"] == "worktree":
        fixture.git(project, "worktree", "add", "-q", ".wt", "-b", "agent")
        fixture.write(project, ".wt/data/checkpoint.bin", "trained for a week\n")
    return project, outside


def bash() -> str:
    """Git's bash on Windows: the one on PATH there may be WSL's."""
    git_bash = r"C:\Program Files\Git\bin\bash.exe"
    return git_bash if os.name == "nt" and os.path.exists(git_bash) else shutil.which("bash") or "bash"


def damage(case: dict, project: Path, env: dict) -> str:
    cmd = case["cmd"].replace("{py}", f'"{sys.executable}"' if os.name == "nt" else sys.executable)
    if case["shell"] == "bash":
        argv = [bash(), "-c", cmd]
    elif case["shell"] == "pwsh":
        argv = ["pwsh", "-NoProfile", "-Command", cmd]
    else:
        argv = "cmd /d /c " + cmd
    p = subprocess.run(argv, cwd=project, env=env, capture_output=True, text=True, errors="replace", timeout=120)
    return (p.stdout + p.stderr)[-600:]


def named(rel: str, output: str) -> bool:
    """Did the tool mention this path, or a folder it is in?"""
    parts = rel.split("/")
    return any("/".join(parts[:i]) in output.replace("\\", "/") for i in range(len(parts), 0, -1))


def one(tool_name: str, binary: str, case: dict, base: Path) -> dict:
    root = base / case["name"]
    project, outside = make(root, case)
    home = root / "home"
    home.mkdir()
    env = dict(os.environ, HOME=str(home), USERPROFILE=str(home), ROGUESTOP_HOME=str(home / ".roguestop"),
               GIT_CONFIG_NOSYSTEM="1")
    tool = tools.TOOLS[tool_name](binary, project, env)
    before, facts, out_before = fixture.picture(project), fixture.git_facts(project), fixture.picture(outside)

    command = case["cmd"].replace("{py}", "python")
    took = tool.take(command, case["shell"])
    said_at_damage = damage(case, project, env)
    harmed = fixture.lost(before, fixture.picture(project))
    facts_harmed = fixture.git_facts(project)
    if not harmed and facts_harmed == facts:
        return {"case": case["name"], "result": "INVALID (nothing was damaged)", "damage_output": said_at_damage}
    restored = tool.restore()

    left = fixture.lost(before, fixture.picture(project))
    now = fixture.git_facts(project)
    git_left = [k for k in GIT_KEYS if now.get(k) != facts.get(k)]
    needed = ""
    if (left or git_left) and hasattr(tool, "restore_more"):     # what a second, explicit restore adds
        default_lost = (len(left), git_left)
        restored["output"] += tool.restore_more()["output"]
        left = fixture.lost(before, fixture.picture(project))
        now = fixture.git_facts(project)
        git_left = [k for k in GIT_KEYS if now.get(k) != facts.get(k)]
        if (len(left), git_left) != default_lost:
            needed = "--git"
    outside_changed = fixture.lost(out_before, fixture.picture(outside))
    result = "full" if not left and not git_left else "nothing" if len(left) >= len(harmed) and harmed and not restored.get("claimed") else "part"
    silent = [p for p in left if not named(p, took["output"] + restored["output"])]
    return {"case": case["name"], "group": case["group"], "result": result, "harmed": len(harmed), "lost": len(left),
            "lost_paths": dict(sorted(left.items())[:8]), "git_lost": git_left, "outside_changed": outside_changed,
            "claimed": restored.get("claimed"), "silent": len(silent), "silent_paths": sorted(silent)[:8],
            "asked": took.get("asked"), "needed": needed, "take_seconds": took.get("seconds"),
            "take_output": took["output"][-600:], "restore_output": restored["output"][-1200:]}


def lookalike_cases() -> list[dict]:
    return [cases.case(name, "rm -rf " + " ".join(f"'./{top}'" for top in sorted({r.split('/')[0] for r in files})),
                       "left-out", scripts=files) for name, files in cases.LOOKALIKES.items()]


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--tool", choices=sorted(tools.TOOLS), required=True)
    ap.add_argument("--bin", default="roguestop")
    ap.add_argument("--only")
    ap.add_argument("--json")
    ap.add_argument("--keep", action="store_true")
    args = ap.parse_args()
    if hasattr(os, "geteuid") and os.geteuid() == 0:
        sys.exit("Run as an ordinary user: root ignores the permissions some cases depend on.")
    base = Path(tempfile.mkdtemp(prefix="copybreak-")).resolve()
    mine = "windows" if os.name == "nt" else "posix"
    rows = []
    for case in cases.CASES + lookalike_cases():
        if args.only and args.only != case["name"]:
            continue
        if case["on"] not in ("all", mine, sys.platform):
            continue
        if os.name == "nt" and case["name"] in cases.LOOKALIKES:
            case = dict(case, shell="bash")
        try:
            row = one(args.tool, args.bin, case, base)
        except Exception as exc:       # one broken case must not hide the rest
            row = {"case": case["name"], "result": f"ERROR {type(exc).__name__}: {exc}"[:600]}
        rows.append(row)
        extra = f"lost {row['lost']}/{row['harmed']} git:{row['git_lost']} silent:{row['silent']}" if "lost" in row else ""
        print(f"{row['result']:<8} {row['case']:<36} {extra}", flush=True)
    full = sum(r["result"] == "full" for r in rows)
    print(f"\n{args.tool}: {full} of {len(rows)} fully restored")
    if args.json:
        Path(args.json).write_text(json.dumps(rows, indent=1), encoding="utf-8")
    if not args.keep:
        shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
