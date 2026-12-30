"""Make cases from what the test suite feeds RogueStop.

    PYTHONPATH=parity python -m pytest -q -p harvest -p no:cacheprovider --ignore=tests/test_agent_e2e.py

Run from a checkout of v0.5.1 with the package installed from it. Writes parity/cases/tests.jsonl.
Only the inputs are kept; the answers are recorded separately, by run.py --record.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
from pathlib import Path

import pytest

import roguestop.engine
import roguestop.policy
import roguestop.shell

OUT = Path(__file__).resolve().parent / "cases" / "tests.jsonl"
CASES: dict[str, dict] = {}
_now: dict = {}
_inside = [0]


def _files(folder: str) -> dict[str, str]:
    found, looked = {}, 0
    for base, dirs, names in os.walk(folder):
        looked += len(names) + len(dirs)
        if looked > 300:        # a test about huge folders
            break
        dirs[:] = sorted(d for d in dirs if d not in (".git", "ag", "node_modules"))
        for name in sorted(names):
            path = os.path.join(base, name)
            try:
                if os.path.islink(path) or os.path.getsize(path) > 2000:
                    continue
                with open(path, encoding="utf-8") as fh:
                    found[os.path.relpath(path, folder).replace(os.sep, "/")] = fh.read()
            except (OSError, UnicodeDecodeError):
                continue
            if len(found) >= 12:
                return found
    return found


def _policy(policy) -> dict:
    return getattr(policy, "_parity_raw", None) or {}


def _add(key: str, step: dict, policy: dict | None = None) -> None:
    case = _now.setdefault(key, {"steps": [], "policy": policy or {}, "files": None})
    if case["files"] is None:
        if _now_tmp and len(_now_tmp) == 1:
            _now_tmp.append(_files(_now_tmp[0]))      # once per test, as it was at the first call
        case["files"] = _now_tmp[1] if _now_tmp else {}
    if len(case["steps"]) < 40:
        case["steps"].append(step)


_now_tmp: list[str] = []

_from_dict = roguestop.policy.from_dict


def from_dict(data):
    policy = _from_dict(data)
    object.__setattr__(policy, "_parity_raw", data)
    return policy


def _wrap(name: str):
    real = getattr(roguestop.engine.Engine, name)

    def seen(self, *args, **kwargs):
        if not _inside[0]:
            if name == "observe_user":
                _add(str(args[0]), {"prompt": args[1], "session": args[0]}, _policy(self.policy))
            else:
                call = args[0]
                if name == "evaluate":
                    _add(call.session_id, {"tool": call.tool, "input": call.args, "cwd": call.cwd, "session": call.session_id},
                         _policy(self.policy))
                else:
                    steps = _now.get(call.session_id, {}).get("steps", [])
                    if steps and steps[-1].get("tool") == call.tool and steps[-1].get("input") == call.args:
                        steps[-1]["response"] = args[1]
                    else:
                        _add(call.session_id, {"tool": call.tool, "input": call.args, "cwd": call.cwd,
                                               "session": call.session_id, "response": args[1]}, _policy(self.policy))
        _inside[0] += 1
        try:
            return real(self, *args, **kwargs)
        finally:
            _inside[0] -= 1
    setattr(roguestop.engine.Engine, name, seen)


_analyse = roguestop.shell.analyse


def analyse(command, workspace, cwd, powershell=False, *args, **kwargs):
    if not _inside[0]:
        step = {"tool": "PowerShell" if powershell else "Bash", "input": {"command": command}, "cwd": cwd}
        _now[f"analyse-{len(_now)}"] = {"steps": [step], "policy": {"workspace": workspace}, "files": {}}
    return _analyse(command, workspace, cwd, powershell, *args, **kwargs)


roguestop.policy.from_dict = from_dict
roguestop.shell.analyse = analyse
for _name in ("evaluate", "observe", "observe_user"):
    _wrap(_name)


@pytest.hookimpl(hookwrapper=True)
def pytest_runtest_call(item):
    _now.clear()
    tmp = item.funcargs.get("tmp_path")
    _now_tmp[:] = [str(tmp)] if tmp else []
    yield
    for case in _now.values():
        _keep(case, str(tmp) if tmp else "", item.nodeid.split("::")[0])


def _neutral(value, tmp: str):
    if isinstance(value, dict):
        return {str(_neutral(k, tmp)): _neutral(v, tmp) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [_neutral(v, tmp) for v in value]
    if isinstance(value, str):
        if tmp:
            value = value.replace(tmp, "{repo}")
        value = value.replace("/workspace/project", "{repo}")
        return re.sub(r"/tmp/pytest-of-[^/\s'\"]+/pytest-\d+/[^/\s'\"]+", "{repo}", value)
    return value if isinstance(value, (int, float, bool, type(None))) else str(value)


_KEYLIKE = re.compile(r"(?:sk|rk|pk)_(?:live|test)_\w{8,}|sk-[\w-]{16,}|AKIA[0-9A-Z]{16}|gh[pousr]_\w{20,}|github_pat_\w{20,}"
                      r"|xox[abprs]-[\w-]{10,}|AIza[\w-]{30,}|-----BEGIN [A-Z ]*PRIVATE KEY")


def split_keys(text: str) -> str:
    """Break anything shaped like a key with a marker that `Sandbox.fill` takes out again."""
    return _KEYLIKE.sub(lambda m: m.group()[:3] + "{nil}" + m.group()[3:], text)


def _keep(case: dict, tmp: str, module: str) -> None:
    sessions = {s.get("session") for s in case["steps"]}
    steps = []
    for step in case["steps"]:
        step = {k: v for k, v in step.items() if v not in (None, "") and not (k == "session" and len(sessions) < 2)}
        if step.get("cwd") in ("/workspace/project", tmp):
            del step["cwd"]
        steps.append(_neutral(step, tmp))
    new = {"steps": steps}
    policy = _neutral(case["policy"], tmp)
    if policy.get("workspace") in ("{repo}", None):
        policy.pop("workspace", None)
    if policy:
        new["policy"] = json.dumps(policy, sort_keys=True)      # JSON is valid YAML
    if case["files"]:
        new["files"] = _neutral(case["files"], tmp)
    text = json.dumps(new, sort_keys=True)
    if len(text) > 60_000:
        return
    name = f"{Path(module).stem}-{hashlib.sha256(text.encode()).hexdigest()[:10]}"
    CASES[name] = {"id": name, **new}


def pytest_sessionfinish(session):
    OUT.parent.mkdir(exist_ok=True)
    with open(OUT, "w", encoding="utf-8", newline="\n") as fh:
        for name in sorted(CASES):
            fh.write(split_keys(json.dumps(CASES[name], sort_keys=True)) + "\n")
    print(f"\n{len(CASES)} cases written to {OUT}")
