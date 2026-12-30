"""When RogueStop's own code fails, a call is asked about, or refused in unattended mode."""

import ast
import io
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

from roguestop import broken, detectors, policy
from roguestop.integrations import claude_code

ROOT = Path(__file__).resolve().parents[1]
BASH = shutil.which("bash", path=r"C:\Program Files\Git\bin") if os.name == "nt" else shutil.which("bash")


@pytest.fixture(autouse=True)
def plugin_env(monkeypatch, tmp_path):
    monkeypatch.setenv("CLAUDE_PLUGIN_ROOT", str(ROOT))
    monkeypatch.setenv("ROGUESTOP_HOME", str(tmp_path / "rs"))
    monkeypatch.delenv("ROGUESTOP_UNATTENDED", raising=False)
    monkeypatch.delenv("ROGUESTOP_POLICY", raising=False)
    policy.forget_seen()
    yield
    policy.forget_seen()


def _event(cwd, tool="Bash", name="PreToolUse"):
    return {"hook_event_name": name, "session_id": "b1", "cwd": str(cwd), "prompt": "hi",
            "tool_name": tool, "tool_input": {"command": "ls", "file_path": str(cwd)}}


def _run(text, expect=""):
    out = io.StringIO()
    assert claude_code.run_hook(io.StringIO(text), out, expect) == 0
    return json.loads(out.getvalue()) if out.getvalue() else {}


def _decision(out):
    return out.get("hookSpecificOutput", {}).get("permissionDecision")


def _crash(monkeypatch):
    def boom(*_):
        raise RuntimeError("boom")
    monkeypatch.setattr(claude_code, "_engine", boom)


def test_a_crash_asks_and_says_how_to_turn_it_off(monkeypatch, tmp_path):
    _crash(monkeypatch)
    out = _run(json.dumps(_event(tmp_path)))
    reason = out["hookSpecificOutput"]["permissionDecisionReason"]
    assert _decision(out) == "ask"
    assert "RogueStop itself has a problem" in reason and "boom" in reason
    assert "/plugin disable roguestop@roguestop" in reason


def test_without_the_plugin_it_names_uninstall(monkeypatch, tmp_path):
    monkeypatch.delenv("CLAUDE_PLUGIN_ROOT")
    _crash(monkeypatch)
    assert "roguestop uninstall" in _run(json.dumps(_event(tmp_path)))["hookSpecificOutput"]["permissionDecisionReason"]


@pytest.mark.parametrize("tool", broken.READ_ONLY)
def test_reading_still_works(monkeypatch, tmp_path, tool):
    _crash(monkeypatch)
    out = _run(json.dumps(_event(tmp_path, tool)))
    assert _decision(out) is None and "has a problem" in out["systemMessage"]


@pytest.mark.parametrize("name", ["UserPromptSubmit", "PostToolUse"])
def test_other_events_only_say_so(monkeypatch, tmp_path, name):
    _crash(monkeypatch)
    out = _run(json.dumps(_event(tmp_path, name=name)))
    assert _decision(out) is None and "boom" in out["systemMessage"]


def test_unattended_from_the_environment_refuses(monkeypatch, tmp_path):
    monkeypatch.setenv("ROGUESTOP_UNATTENDED", "1")
    _crash(monkeypatch)
    assert _decision(_run(json.dumps(_event(tmp_path)))) == "deny"


@pytest.mark.parametrize("where", ["rs/policy.yaml", "project/.roguestop.yaml"])
def test_unattended_from_a_policy_file_refuses(monkeypatch, tmp_path, where):
    project = tmp_path / "project" / "sub"
    project.mkdir(parents=True)
    (tmp_path / "rs").mkdir()
    (tmp_path / where).write_text("unattended: true\n")
    _crash(monkeypatch)
    assert _decision(_run(json.dumps(_event(project)))) == "deny"


def test_unreadable_input_before_a_call_asks():
    assert _decision(_run("", "PreToolUse")) == "ask"
    assert _decision(_run("not json", "PreToolUse")) == "ask"
    assert _decision(_run("not json")) is None


def test_a_crashed_rule_asks(monkeypatch, tmp_path):
    def boom(_):
        raise RuntimeError("boom")
    monkeypatch.setitem(detectors.REGISTRY, next(iter(detectors.REGISTRY)), boom)
    out = _run(json.dumps(_event(tmp_path)))
    assert _decision(out) == "ask" and "crashed" in out["hookSpecificOutput"]["permissionDecisionReason"]


def test_fallback_parses_on_old_pythons():
    ast.parse((ROOT / "src" / "roguestop" / "broken.py").read_text(encoding="utf-8"), feature_version=(3, 6))


# -- the plugin's real hook command, with a broken copy of the plugin ----------------


def _plugin(tmp_path, file, text, event="PreToolUse"):
    plugin = tmp_path / "plugin"
    for folder in ("hooks", "src"):
        shutil.copytree(ROOT / folder, plugin / folder, ignore=shutil.ignore_patterns("__pycache__"))
    (plugin / file).write_text(text, encoding="utf-8")
    hooks = json.loads((plugin / "hooks" / "hooks.json").read_text(encoding="utf-8"))["hooks"]
    command = hooks[event][0]["hooks"][0]["command"].replace("${CLAUDE_PLUGIN_ROOT}", plugin.as_posix())
    real = f'#!/bin/sh\nexec "{Path(sys.executable).as_posix()}" "$@"\n'
    programs = tmp_path / "bin"
    programs.mkdir()
    (programs / "python3").write_text(real, encoding="utf-8", newline="\n")
    (programs / "python3").chmod(0o755)
    (programs / "python").write_text("#!/bin/sh\nexit 49\n", encoding="utf-8", newline="\n")
    (programs / "python").chmod(0o755)
    env = {**os.environ, "CLAUDE_PLUGIN_ROOT": str(plugin)}
    return subprocess.run([BASH, "-c", f'PATH="$(cd "$1" && pwd)"; {command}', "hook", str(programs)],
                          input=json.dumps(_event(tmp_path, name=event)).encode(), capture_output=True, env=env, timeout=60)


@pytest.mark.skipif(not BASH, reason="needs bash")
@pytest.mark.parametrize("file, text", [
    ("src/roguestop/integrations/claude_code.py", "raise ImportError('broken install')\n"),
    ("src/roguestop/integrations/claude_code.py", "this is not python\n"),
    ("hooks/find_python.py", "this is not python\n"),
    ("hooks/roguestop_hook.py", "import sys\nsys.stdin.read()\nsys.exit(137)\n"),     # killed part way
])
def test_a_broken_plugin_asks(tmp_path, file, text):
    out = _plugin(tmp_path, file, text)
    assert out.returncode == 0, out.stderr
    assert _decision(json.loads(out.stdout)) == "ask", out.stdout


@pytest.mark.skipif(not BASH, reason="needs bash")
def test_a_broken_plugin_still_tells_the_user_at_the_prompt(tmp_path):
    out = _plugin(tmp_path, "src/roguestop/integrations/claude_code.py", "raise ImportError('broken')\n", "UserPromptSubmit")
    assert out.returncode == 0 and "NOT protecting" in json.loads(out.stdout)["systemMessage"]
