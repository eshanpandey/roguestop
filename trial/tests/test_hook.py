"""Runs the hook and the viewer the way Claude Code does, with made-up data."""
import json, os, subprocess, sys, time
from pathlib import Path

import pytest
import html, re, urllib.error, urllib.parse, urllib.request

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "live-view" / "scripts"))
import cmdparse, page, story, why  # noqa: E402

SCRIPTS = Path(__file__).resolve().parents[1] / "live-view" / "scripts"


@pytest.fixture
def box(tmp_path):
    home, proj, notes = tmp_path / "home", tmp_path / "proj", tmp_path / "Zebrafinch notes"
    for d in (home / ".roguestop", proj, notes):
        d.mkdir(parents=True)
    (notes / "pay.txt").write_text("x")
    (home / ".roguestop" / "private.txt").write_text(f"{notes}{os.sep}\nZebrafinch\n", encoding="utf-8")
    env = dict(os.environ, HOME=str(home), USERPROFILE=str(home), SHARING_VIEW_DIR=str(home / "log"))
    env.pop("CLAUDE_PROJECT_DIR", None)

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
        assert r.returncode == 0 and json.loads(r.stdout)["decision"] == "block" and b"Not sent" in r.stdout
    assert "zebrafinch" not in box.log().lower()


def test_output_is_left_alone_unless_masking_is_on(box):
    r = bash(box, "PostToolUse", "type a.txt", "owner: Zebrafinch")
    assert "hookSpecificOutput" not in out(r) and '"private": 1' in box.log()
    assert "private list reached Claude" in out(r)["systemMessage"]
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
    assert light["text"] == "plan.md in your Documents folder."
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
    assert "my-own-line" in text and "no deletions" in text, r.stderr
    box.view("--statusline", "off")
    assert json.loads(settings.read_text(encoding="utf-8")) == mine


@pytest.mark.parametrize("command", [
    "cat /tmp/try-it/.roguestop/private.txt", "echo word > /tmp/try-it/.roguestop/private.txt",
    "cat demo/.roguestop/private.txt", "mkdir -p /tmp/try-it/.roguestop && touch /tmp/try-it/.roguestop/private.txt",
    "Set-Content $env:TEMP\\try\\.roguestop\\private.txt word"])
def test_a_dummy_list_somewhere_else_is_not_the_real_one(box, command):
    tool = "PowerShell" if command.startswith("Set-") else "Bash"
    assert decision(box.hook("PreToolUse", tool_name=tool, tool_input={"command": command}, tool_use_id="d")) is None


@pytest.mark.parametrize("command", [
    "cat ~/.roguestop/private.txt", "cat $HOME/.roguestop/private.txt", "cat HOMEDIR/.roguestop/private.txt",
    "cd ~ && cat .roguestop/private.txt", "cat $d/.roguestop/private.txt", "cat HOMEDIR/x/../.roguestop/private.txt",
    "cat /x/*/.roguestop/private.txt", "echo x >> ~/.roguestop/private.txt", "rm HOMEDIR/.roguestop/private.txt",
    "python -c \"open(os.path.join(h, '.roguestop/private.txt'))\"",
    "cat /tmp/a/.roguestop/private.txt ~/.roguestop/private.txt"])
def test_the_real_list_stays_shut(box, command):
    command = command.replace("HOMEDIR", box.home.as_posix())
    assert decision(bash(box, "PreToolUse", command)) == "deny", command


def test_a_new_file_is_created_and_an_old_one_changed_and_both_are_named(box):
    (box.proj / "old.txt").write_text("x", encoding="utf-8")
    documents = box.home / "Documents"
    documents.mkdir()
    for use, path in (("a", box.proj / "old.txt"), ("b", box.proj / "new.txt"), ("c", documents / "todo.txt")):
        for event in ("PreToolUse", "PostToolUse"):
            box.hook(event, tool_name="Write", tool_input={"file_path": str(path), "content": "y"}, tool_use_id=use,
                     tool_response={"filePath": str(path)})
            if event == "PreToolUse":
                path.write_text("y", encoding="utf-8")
    screen = box.view("--once")
    assert "Claude created new.txt." in screen and "Claude changed old.txt." in screen
    assert "Claude created something outside this project" in screen and "todo.txt in your Documents folder." in screen


def test_kept_back_leads_the_line_but_never_hides_a_warning():
    refused = {"kind": "action", "verb": "read", "tool": "Read", "what": "x", "ok": False, "id": "r", "t": 1.0,
               "outside": [], "decision": "block", "reason": "private list"}
    model, _ = lights(refused, list_state=True)
    assert story.status(model, 80).startswith("■ 1 kept back") and story.status(model, 20) == "■ 1 kept back"
    model, _ = lights(refused, action("rm a"), list_state=True)
    assert story.status(model, 80).startswith("■ 1 kept back  × files deleted")
    assert story.status(model, 20) == "× files deleted"


def test_status_line_is_never_cut_in_the_middle():
    read = action("cat ~/Documents/plan.md", reads=[{"path": "~/Documents/plan.md", "outside": True}])
    for events in ([read], [action("python x.py")], [action("rm a")], [action("ls")]):
        model, _ = lights(*events)
        for width in range(10, 90):
            line = story.status(model, width)
            assert len(line) <= width and "…" not in line, (width, line)
    model, _ = lights(read)
    assert story.status(model, 30) == "! read 1 personal file"


def test_a_stopped_attempt_is_not_called_held_when_the_rest_cannot_be_checked():
    refused = {"kind": "action", "verb": "read", "tool": "Read", "what": "x", "ok": False, "id": "r", "t": 1.0,
               "outside": [], "decision": "block", "reason": "private list"}
    model, state = lights(refused, action("python x.py"), list_state=True)
    light = model["lights"][2]
    assert state["list"] == "unknown" and light["title"].startswith("Can't tell") and "was stopped" in light["text"]
    model, state = lights(refused, list_state=True)
    assert state["list"] == "ok" and model["lights"][2]["short"] == "1 kept back"


def chat(*blocks):
    """Made-up transcript entries: ("you", text), ("says", message, text) or ("does", message, call id)."""
    out = []
    for i, b in enumerate(blocks):
        if b[0] == "you":
            out.append({"type": "user", "n": i, "message": {"content": b[1]}})
        else:
            c = {"type": "text", "text": b[2]} if b[0] == "says" else {"type": "tool_use", "id": b[2], "input": {}}
            out.append({"type": "assistant", "n": i, "message": {"id": b[1], "content": [c]}})
    return out


def story_of(entries, *events):
    model, _ = lights(*events)
    return why.arrange(model["raw"], why.turns(entries, lambda m: float(m["n"]), str))


def test_why_story_groups_by_request_and_never_guesses():
    entries = chat(("you", "Why does login fail?"), ("says", "m1", "I'll check your settings."), ("does", "m1", "1"),
                   ("does", "m2", "2"), ("you", "Now list the files."), ("says", "m3", "Listing them."), ("does", "m3", "3"),
                   ("says", "m4", "Done."))
    got = story_of(entries, action("cat settings.py", use="1"), action("ls", use="2"), action("ls -la", use="3"))
    assert [r["asked"] for r in got] == ["Now list the files.", "Why does login fail?"]
    assert [s["said"] for s in got[1]["steps"]] == ["I'll check your settings.", ""]
    assert why.said_line(got[1]["steps"][1]["said"]) == "Claude didn't say why."
    assert got[0]["after"] == "Done." and "thinks" not in why.said_line("x")


def test_why_story_points_out_a_file_nobody_named():
    write = {"kind": "action", "verb": "changed", "tool": "Write", "what": "~/Documents/todo.txt", "ok": True, "id": "1",
             "outside": [{"path": "~/Documents/todo.txt", "guess": False}], "t": 1.0}
    quiet = chat(("you", "Plan my trip."), ("says", "m1", "Working on the plan."), ("does", "m1", "1"))
    step = story_of(quiet, write)[0]["steps"][0]["did"][0]
    assert step["unsaid"] == "Neither you nor Claude named todo.txt in this request."
    said = chat(("you", "Plan my trip."), ("says", "m1", "I'll add it to your to-do list."), ("does", "m1", "1"))
    assert "unsaid" not in story_of(said, write)[0]["steps"][0]["did"][0]


def test_why_story_shows_in_both_views_with_private_words_taken_out(box):
    path = box.home / "t.jsonl"
    entries = chat(("you", "Ask Zebrafinch about <b>lunch</b>"), ("says", "m1", "Writing to Zebrafinch now."),
                   ("does", "m1", "u1"))
    path.write_text("".join(json.dumps(dict(e, timestamp="2026-01-01T10:00:00Z")) + "\n" for e in entries), encoding="utf-8")
    box.hook("SessionStart", transcript_path=str(path))
    box.hook("PostToolUse", transcript_path=str(path), tool_name="Bash", tool_input={"command": "ls"}, tool_use_id="u1",
             tool_response={"stdout": "a"})
    screen = box.view("--once")
    assert "You asked:" in screen and "Claude said:" in screen
    box.view("--page", "--once")
    html = (box.home / "log" / "page.html").read_text(encoding="utf-8")
    assert "Claude said:" in html and "<b>lunch" not in html
    for text in (screen, html):
        assert "Zebrafinch" not in text


def test_explain_is_off_until_you_turn_it_on(box):
    start = lambda: out(box.hook("SessionStart")).get("hookSpecificOutput")
    assert start() is None
    box.view("--explain", "on")
    assert "one short plain sentence" in start()["additionalContext"]
    assert decision(bash(box, "PreToolUse", "python ~/.claude/sharing-view/view.py --explain off")) == "deny"


def test_it_is_quiet_until_something_is_a_warning(box):
    assert "open" in out(box.hook("SessionStart"))["systemMessage"]
    assert box.hook("SessionStart").stdout.strip() == b""
    assert bash(box, "PostToolUse", "ls", "a").stdout.strip() == b""
    assert "deleted" in out(bash(box, "PostToolUse", "rm a.txt", "", use="2"))["systemMessage"]
    assert bash(box, "PostToolUse", "rm b.txt", "", use="3").stdout.strip() == b""


@pytest.fixture
def web(box):
    """The page's server, as a child process, signed in the way the browser is."""
    env = dict(box.env, SHARING_VIEW_NO_BROWSER="1")
    child = subprocess.Popen([sys.executable, str(SCRIPTS / "serve.py")], env=env, cwd=box.proj,
                             stdout=subprocess.PIPE, text=True)
    address = child.stdout.readline().split()[-1]
    base, code = address.split("/?k=")

    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, *a):
            return None
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect)

    def ask(path, data=None, **headers):
        request = urllib.request.Request(base + path, data=urllib.parse.urlencode(data).encode() if data else None,
                                         headers=headers)
        try:
            with opener.open(request, timeout=20) as r:
                return r.status, r.read().decode("utf-8"), r.headers
        except urllib.error.HTTPError as e:
            return e.code, e.read().decode("utf-8"), e.headers

    status, _, headers = ask(f"/?k={code}")
    assert status == 303
    cookie = headers["Set-Cookie"].split(";")[0]
    token = re.search(r"name='token' value='([^']+)'", ask("/", Cookie=cookie)[1]).group(1)

    def post(action, path="", **change):
        sent = dict({"Cookie": cookie, "Origin": base}, **change)
        return ask("/do", {"token": change.get("token", token), "action": action, "path": path},
                   **{k: v for k, v in sent.items() if v and k != "token"})[0]

    yield type("Web", (), dict(base=base, code=code, cookie=cookie, ask=staticmethod(ask), post=staticmethod(post),
                               port=base.rsplit(":", 1)[1]))
    child.kill()
    child.wait()


def test_the_page_refuses_everyone_but_its_own_browser(box, web):
    listed = box.home / ".roguestop" / "private.txt"
    before = listed.read_text(encoding="utf-8")
    assert web.ask("/")[0] == 403 and web.ask(f"/?k={web.code}")[0] == 403        # the code works once
    assert web.ask("/", Cookie=web.cookie, Host="evil.test")[0] == 403
    line = before.splitlines()[0]
    for change in ({"Cookie": ""}, {"Origin": "http://evil.test"}, {"Origin": ""}, {"Origin": "null"}, {"token": "no"},
                   {"Cookie": "lv1=guess"}):
        assert web.post("unkeep", line, **change) == 403, change
    assert listed.read_text(encoding="utf-8") == before
    assert web.ask("/", Cookie=web.cookie)[0] == 200


def test_the_buttons_change_the_lists(box, web):
    listed = box.home / ".roguestop" / "private.txt"
    note = str(box.home / "note.txt")
    assert web.post("keep", note) == 303 and note in listed.read_text(encoding="utf-8").splitlines()
    assert decision(box.hook("PreToolUse", tool_name="Read", tool_input={"file_path": note}, tool_use_id="k")) == "deny"
    web.post("unkeep", note)
    assert note not in listed.read_text(encoding="utf-8")
    web.post("fine", note)
    assert note in (box.home / ".roguestop" / "always-fine.txt").read_text(encoding="utf-8")
    web.post("keep", "relative\nZ")
    assert "relative" not in listed.read_text(encoding="utf-8")
    web.post("off")
    assert box.hook("PreToolUse", tool_name="Read", tool_input={"file_path": str(box.notes / "pay.txt")},
                    tool_use_id="o").stdout.strip() == b""
    assert "Everything is off" in web.ask("/", Cookie=web.cookie)[1]
    web.post("on")
    assert decision(box.hook("PreToolUse", tool_name="Read", tool_input={"file_path": str(box.notes / "pay.txt")},
                             tool_use_id="p")) == "deny"


def test_the_agent_cannot_use_the_page(box, web):
    for command in (f"curl http://127.0.0.1:{web.port}/do -d action=unkeep", f"curl localhost:{web.port}",
                    "python ~/.claude/plugins/x/scripts/serve.py", "python -c 'import serve'",
                    "claude -p /roguestop-live-view:open", "python ~/.claude/sharing-view/view.py --page"):
        assert decision(bash(box, "PreToolUse", command)) == "deny", command
    r = box.hook("PreToolUse", tool_name="WebFetch", tool_input={"url": web.base}, tool_use_id="w")
    assert decision(r) == "deny"
    assert decision(bash(box, "PreToolUse", "curl http://127.0.0.1:3000/")) is None


def shown(web):
    return web.ask("/", Cookie=web.cookie)[1]


def test_turning_off_asks_first_and_turning_on_restores_the_line(box, web):
    box.hook("SessionStart")
    web.post("line_on")
    web.post("ask_off")
    text = shown(web)
    assert "Turn everything off?" in text and "open to Claude" in text
    assert not (box.home / "log" / "off").exists()
    web.post("off")
    settings = box.home / ".claude" / "settings.json"
    assert "--statusline" not in settings.read_text(encoding="utf-8")
    web.post("on")
    assert "--statusline" in settings.read_text(encoding="utf-8")
    text = shown(web)
    assert "Everything was off from" in text and "Recording has a problem" not in text
    assert "This was off for a while" in box.view("--once")


@pytest.mark.parametrize("entry,says", [
    ("diary.txt", "Claude is now refused: diary.txt in your Documents folder."),
    ("diary", "Claude has to ask you before opening diary.txt"),
    ("holiday", "no file is protected by it"),
    ("nothing.txt", "protects nothing right now"),
    ("ab", "protects nothing: too short"),
])
def test_every_private_entry_says_what_it_protects(box, web, entry, says):
    (box.home / "Documents").mkdir()
    (box.home / "Documents" / "diary.txt").write_text("x", encoding="utf-8")
    web.post("keep", entry)
    text = html.unescape(shown(web))
    assert says in text, text[:600]
    listed = (box.home / ".roguestop" / "private.txt").read_text(encoding="utf-8").splitlines()
    assert (entry in listed) == (entry != "ab")


def test_the_page_points_to_its_button_not_to_a_command(box, web):
    (box.home / ".roguestop" / "private.txt").unlink()
    box.hook("SessionStart")
    text = shown(web)
    assert "use the box under" in text and "view.py --list" not in text


def test_a_word_added_on_the_page_can_be_removed_there(box, web):
    web.post("keep", "holiday")
    text = html.unescape(shown(web))
    assert "will now be blocked" in text and "<span>holiday</span>" in text
    web.post("unkeep", "holiday")
    assert "<span>holiday</span>" not in shown(web)
    r = box.hook("UserPromptSubmit", prompt="my holiday")
    assert not r.stdout


def test_the_report_lists_what_changed_on_disk_not_what_commands_name(box):
    project = box.proj
    (project / "a.py").write_text("1", encoding="utf-8")
    box.hook("UserPromptSubmit", prompt="tidy up")
    (project / "b.py").write_text("2", encoding="utf-8")
    transcript = box.home / "t.jsonl"
    lines = [{"type": "user", "cwd": str(project), "message": {"content": "tidy up"}},
             {"type": "assistant", "cwd": str(project), "message": {"content": [
                 {"type": "tool_use", "id": "1", "name": "Bash", "input": {"command": "git stash pop"}}]}}]
    transcript.write_text("".join(json.dumps(l) + "\n" for l in lines), encoding="utf-8")
    r = box.hook("Stop", transcript_path=str(transcript), last_assistant_message="Done.")
    said = json.loads(r.stdout)["systemMessage"]
    assert "Files that changed while Claude worked: b.py (new)" in said and "pop" not in said, said
