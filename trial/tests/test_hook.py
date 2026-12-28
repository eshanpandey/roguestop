"""Runs the hook and the viewer the way Claude Code does, with made-up data."""
import json, os, subprocess, sys, time
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "live-view" / "scripts"))
import cmdparse, page, story  # noqa: E402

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
    assert "Recording has a problem" in box.view("--once")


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
    assert "What happened" in screen and "1 email" in box.view("--once", "--details")
    assert "SESSION RECEIPT" in box.view("--receipt")
    launcher = box.home / "log" / "view.py"
    r = subprocess.run([sys.executable, str(launcher), "--receipt"], capture_output=True, env=box.env, cwd=box.proj)
    assert b"SESSION RECEIPT" in r.stdout


def test_outside_the_project(box):
    far = str(box.home / "elsewhere.txt")
    bash(box, "PostToolUse", f'type "{far}" ; type inside.txt', "x", tool="PowerShell")
    action = next(json.loads(l) for l in box.log().splitlines() if '"action"' in l)
    assert len(action["outside"]) == 1 and action["outside"][0]["guess"] is True


def actions(box):
    return [json.loads(l) for l in box.log().splitlines() if '"kind": "action"' in l]


def ran(box, command, stdout="x", tool="Bash"):
    bash(box, "PostToolUse", command, stdout, tool=tool)
    return actions(box)[-1]


def test_files_read_by_commands_are_named(box):
    far = box.home / "O'Tester folder"
    far.mkdir()
    (far / "diary.md").write_text("x")
    (box.proj / "in.txt").write_text("x")
    a = ran(box, f'cat "{(far / "diary.md").as_posix()}" | head -60 2>&1; echo "===EXIT:$?==="')
    assert [r["outside"] for r in a["reads"]] == [True] and a["reads"][0]["path"].endswith("diary.md")
    assert a["reads"][0]["path"].startswith("~") and len(a["outside"]) == 1
    assert "EXIT" not in a["what"] and "2>&1" not in a["what"] and "head -60" in a["what"]
    for command in ("grep -n x in.txt", "sed -n 1,5p in.txt", "wc -l < in.txt", "head -n 3 in.txt"):
        assert [r["path"] for r in ran(box, command)["reads"]] == ["in.txt"], command
    assert ran(box, "claude plugin list")["reads"] == []
    assert ran(box, "echo cat in.txt")["reads"] == []
    a = ran(box, f'Get-Content -TotalCount 5 "{far / "diary.md"}"', tool="PowerShell")
    assert len(a["reads"]) == 1


def test_outside_file_leads_the_view_and_counts_agree(box):
    far = box.home / "diary.md"
    far.write_text("x")
    box.hook("SessionStart")
    ran(box, "claude plugin list")
    bash(box, "PostToolUse", f'cat "{far.as_posix()}"', "dear diary", use="t2")
    screen = box.view("--once", "--technical")
    assert screen.index("OUTSIDE YOUR PROJECT (1)") < screen.index("WHAT HAPPENED")
    assert "SENT TO MODEL" in screen and "files read 1 (1 guessed)" in screen
    assert "sent to the model 2" in screen and screen.count("claude plugin list") == 1
    assert "Files read by commands" in box.view("--receipt")


def test_pause_and_only_stop_the_log_but_not_the_private_list(box):
    box.view("--pause")
    box.hook("SessionStart")
    ran(box, "ls") if False else bash(box, "PostToolUse", "ls", "x")
    assert box.log() == ""
    assert decision(box.hook("PreToolUse", tool_name="Read", tool_use_id="r",
                             tool_input={"file_path": str(box.notes / "pay.txt")})) == "deny"
    assert box.log() == ""
    box.view("--resume")
    box.view("--only")     # records only in box.proj, the folder the view runs in
    box.hook("SessionStart")
    assert box.log()
    (box.home / "log" / "only-folders.txt").write_text(str(box.notes), encoding="utf-8")
    before = box.log()
    bash(box, "PostToolUse", "ls", "x", use="t9")
    assert box.log().count('"action"') == before.count('"action"') and '"skipped"' in box.log()
    box.view("--everywhere")
    bash(box, "PostToolUse", "ls", "x", use="t10")
    assert box.log().count('"action"') == before.count('"action"') + 1


def action(command, tool="Bash", use="1", **extra):
    does = cmdparse.classify(tool, command)
    does["writes"] = [{"path": p, "outside": False} for p in does["writes"]]
    return dict({"kind": "action", "verb": "ran", "tool": tool, "what": "$ " + command, "ok": True, "id": use,
                 "outside": [], "reads": [], "does": does, "t": 1.0}, **extra)


def lights(*events, **k):
    k.setdefault("places", [])
    model = story.build(list(events), **k)
    return model, {l["key"]: l["state"] for l in model["lights"]}


@pytest.mark.parametrize("tool,command", [("Bash", "rm -rf build"), ("PowerShell", "Remove-Item -Recurse build"),
                                          ("Bash", "git reset --hard"), ("Bash", "find . -name x -delete")])
def test_deleting_is_a_warning(tool, command):
    model, state = lights(action(command, tool))
    assert state["files"] == "bad" and model["headline"] == "One thing to look at"


@pytest.mark.parametrize("tool,command", [("Bash", "python tidy.py"), ("Bash", "npm test"), ("Bash", "./run.sh"),
                                          ("PowerShell", "node x.js"), ("Bash", "echo $(whoami)")])
def test_a_program_that_cannot_be_seen_inside_is_never_green(tool, command):
    model, state = lights(action(command, tool), list_state=True)
    assert set(state.values()) == {"unknown"}
    assert "safe" not in model["lights"][0]["title"].replace("all safe", "")


@pytest.mark.parametrize("command", ["ls -la", "claude plugin list", "git status && git log -3", "cat a.txt | head -5"])
def test_routine_looking_is_quiet(command):
    model, state = lights(action(command), list_state=True)
    assert set(state.values()) == {"ok"} and model["headline"] == "Nothing needs your attention"


def test_personal_file_is_said_in_plain_words():
    read = action("cat ~/Documents/plan.md", reads=[{"path": "~/Documents/plan.md", "outside": True}],
                  outside=[{"path": "~/Documents/plan.md", "guess": True}])
    got = {"kind": "sent", "source": "tool", "id": "1", "what": "x", "chars": 9, "found": {}, "private": 0, "t": 1.0}
    model, state = lights(read, got)
    light = model["lights"][1]
    assert state["outside"] == "look" and light["title"] == "Claude read something personal"
    assert light["text"] == "1 note from your Documents folder."
    assert not any(c in model["story"][0]["text"] for c in "/\\$")
    model, state = lights(read, got, places=["~/Documents"])
    assert state["outside"] == "ok" and "marked as fine" in model["story"][0]["text"]


def test_claudes_own_notes_do_not_warn_but_a_word_getting_through_does():
    note = "~/.claude/projects/p/memory/MEMORY.md"
    read = {"kind": "action", "verb": "read", "tool": "Read", "what": note, "ok": True, "id": "1", "t": 1.0,
            "outside": [{"path": note, "guess": False}]}
    assert lights(read)[1]["outside"] == "ok"
    leak = {"kind": "sent", "source": "tool", "id": "1", "what": "x", "chars": 9, "found": {}, "private": 1, "t": 1.0}
    assert lights(read, leak, list_state=True)[1]["list"] == "bad"


def test_problems_and_pauses_take_away_green():
    assert lights(action("ls"), problems=["1 step not recorded"], list_state=True)[0]["headline"] == "Recording has a problem"
    model, state = lights(action("ls"), paused=True, list_state=True)
    assert model["headline"] == "Recording is paused" and "ok" not in state.values()


def test_page_escapes_names_and_loads_nothing():
    name = "<img src=x onerror=alert(1)>'\".md"
    model, _ = lights({"kind": "action", "verb": "changed", "tool": "Write", "what": name, "ok": True, "id": "1",
                       "outside": [], "t": 1.0})
    text = page.render(model, "</style><script>bad()</script>")
    assert "<img" not in text and "<script>bad" not in text and text.count("<script>") == 1
    assert "default-src 'none'" in text and "http://" not in text and "https://" not in text


def test_the_agent_cannot_quiet_the_view(box):
    for command in ("python ~/.claude/sharing-view/view.py --fine ~/Documents", "echo x >> ~/.roguestop/always-fine.txt",
                    "rm -rf ~/.claude/sharing-view/"):
        assert decision(bash(box, "PreToolUse", command)) == "deny", command
    assert decision(bash(box, "PreToolUse", "python ~/.claude/sharing-view/view.py --once")) is None


def test_status_line_keeps_the_one_you_had(box):
    settings = box.home / ".claude" / "settings.json"
    settings.parent.mkdir(exist_ok=True)
    mine = {"statusLine": {"type": "command", "command": "echo my-own-line", "padding": 1}, "theme": "dark"}
    settings.write_text(json.dumps(mine), encoding="utf-8")
    box.hook("SessionStart")
    box.view("--statusline", "on")
    box.view("--statusline", "on")
    now = json.loads(settings.read_text(encoding="utf-8"))
    assert now["theme"] == "dark" and "--statusline" in now["statusLine"]["command"]
    r = subprocess.run(now["statusLine"]["command"], shell=True, capture_output=True, env=box.env,
                       input=json.dumps({"session_id": "s1", "cwd": str(box.proj)}).encode(), timeout=30)
    text = r.stdout.decode("utf-8")
    assert "my-own-line" in text and "files safe" in text, r.stderr
    box.view("--statusline", "off")
    assert json.loads(settings.read_text(encoding="utf-8")) == mine
