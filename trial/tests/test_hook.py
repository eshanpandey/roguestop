"""Runs the hook and the viewer the way Claude Code does, with made-up data."""
import json, os, subprocess, sys, time
from pathlib import Path

import pytest

SCRIPTS = Path(__file__).resolve().parents[1] / "live-view" / "scripts"


@pytest.fixture
def box(tmp_path):
    home, proj, notes = tmp_path / "home", tmp_path / "proj", tmp_path / "Zebrafinch notes"
    for d in (home / ".roguestop", proj, notes):
        d.mkdir(parents=True)
    (notes / "pay.txt").write_text("x")
    (home / ".roguestop" / "private.txt").write_text(f"{notes}{os.sep}\nZebrafinch\n", encoding="utf-8")
    env = dict(os.environ, HOME=str(home), USERPROFILE=str(home), SHARING_VIEW_DIR=str(home / "log"))

    def hook(event, raw=None, **d):
        d = dict(d, hook_event_name=event, session_id="s1", cwd=str(proj))
        return subprocess.run([sys.executable, str(SCRIPTS / "record.py")], input=raw or json.dumps(d).encode(),
                              capture_output=True, env=env, timeout=60)

    def log():
        p = home / "log" / "s1.jsonl"
        return p.read_text(encoding="utf-8") if p.exists() else ""

    def view(*args):
        return subprocess.run([sys.executable, str(SCRIPTS / "view.py"), *args], capture_output=True, env=env,
                              cwd=proj, timeout=60).stdout.decode("utf-8")

    return type("Box", (), dict(home=home, proj=proj, notes=notes, env=env, hook=staticmethod(hook),
                                log=staticmethod(log), view=staticmethod(view)))


def out(r):
    return json.loads(r.stdout) if r.stdout.strip() else {}


def decision(r):
    return out(r).get("hookSpecificOutput", {}).get("permissionDecision")


def bash(box, event, command, stdout="", tool="Bash", use="t1"):
    extra = {"tool_response": {"stdout": stdout, "stderr": "", "interrupted": False}} if event == "PostToolUse" else {}
    return box.hook(event, tool_name=tool, tool_input={"command": command}, tool_use_id=use, **extra)


@pytest.mark.parametrize("tool", ["Bash", "PowerShell"])
def test_listed_file_is_refused_and_not_named_in_the_log(box, tool):
    r = bash(box, "PreToolUse", f'cat "{box.notes / "pay.txt"}"', tool=tool)
    assert decision(r) == "deny"
    assert "something on your private list" in box.log()
    assert "Zebrafinch" not in box.log()


def test_read_tool_on_listed_file_is_refused(box):
    r = box.hook("PreToolUse", tool_name="Read", tool_input={"file_path": str(box.notes / "pay.txt")}, tool_use_id="t")
    assert decision(r) == "deny"


def test_prompt_with_listed_word_or_mention_is_stopped(box):
    for prompt in ("ask about zebrafinch", f'see @"{box.notes / "pay.txt"}"'):
        r = box.hook("UserPromptSubmit", prompt=prompt)
        assert r.returncode == 2 and b"Not sent" in r.stderr
    assert "zebrafinch" not in box.log().lower()


def test_output_is_left_alone_unless_masking_is_on(box):
    r = bash(box, "PostToolUse", "type a.txt", "owner: Zebrafinch")
    assert r.stdout.strip() == b"" and '"private": 1' in box.log()
    box.view("--mask", "on")
    r = bash(box, "PostToolUse", "type a.txt", "owner: Zebrafinch")
    assert "Zebrafinch" not in out(r)["hookSpecificOutput"]["updatedToolOutput"]["stdout"]
    assert "Zebrafinch" not in box.log()


def test_placeholder_is_never_written_back(box):
    marker = "[HIDDEN-BY-" + "LIVE-VIEW]"
    r = box.hook("PreToolUse", tool_name="Write", tool_use_id="w",
                 tool_input={"file_path": str(box.proj / "a.py"), "content": f"name = '{marker}'"})
    assert decision(r) == "deny"
    assert decision(bash(box, "PreToolUse", f"echo '{marker}' > a.txt", tool="PowerShell")) == "deny"


def test_no_contents_or_words_are_stored(box):
    secret = "sk_" + "live_" + "Q" * 24
    bash(box, "PostToolUse", f"echo Zebrafinch {secret}", f"Zebrafinch {secret} someone@example.com body-text-9")
    log = box.log()
    for leaked in ("Zebrafinch", secret, "someone@example.com", "body-text-9"):
        assert leaked not in log


@pytest.mark.parametrize("fault", ["crash", "slow"])
def test_broken_or_slow_hook_lets_work_go_on_and_says_so(box, fault):
    box.env.update(SHARING_VIEW_TEST_FAULT=fault, SHARING_VIEW_LIMIT="1")
    r = bash(box, "PreToolUse", "ls")
    assert r.returncode == 0 and decision(r) is None
    assert "not recorded" in out(r)["systemMessage"]
    r = box.hook("UserPromptSubmit", prompt="hello")
    assert r.returncode == 0
    del box.env["SHARING_VIEW_TEST_FAULT"]
    box.hook("SessionStart")
    assert "RECORDING PROBLEM" in box.view("--once")


def test_bad_input_does_not_block(box):
    r = box.hook("PreToolUse", raw=b"not json")
    assert r.returncode == 0


def test_large_awkward_text_is_quick(box):
    for text in ("a." * 400_000, "a-" * 400_000, "x" * 800_000, "1 " * 400_000):
        started = time.time()
        r = bash(box, "PostToolUse", "type big.txt", text)
        assert r.returncode == 0 and time.time() - started < 12
        assert b"not recorded" not in r.stdout, text[:4]


def test_old_logs_are_deleted(box):
    old = box.home / "log" / "old.jsonl"
    old.parent.mkdir(exist_ok=True)
    old.write_text("{}\n")
    then = time.time() - 8 * 86400
    os.utime(old, (then, then))
    box.hook("SessionStart")
    assert not old.exists() and box.log()


def test_view_receipt_and_launcher(box):
    box.hook("SessionStart")
    bash(box, "PostToolUse", "type a.txt", "mail someone@example.com")
    screen = box.view("--once")
    assert "recording" in screen and "1 email" in screen
    assert "SESSION RECEIPT" in box.view("--receipt")
    launcher = box.home / "log" / "view.py"
    r = subprocess.run([sys.executable, str(launcher), "--receipt"], capture_output=True, env=box.env, cwd=box.proj)
    assert b"SESSION RECEIPT" in r.stdout


def test_outside_the_project(box):
    far = str(box.home / "elsewhere.txt")
    bash(box, "PostToolUse", f'type "{far}" ; type inside.txt', "x", tool="PowerShell")
    action = next(json.loads(l) for l in box.log().splitlines() if '"action"' in l)
    assert len(action["outside"]) == 1 and action["outside"][0]["guess"] is True
