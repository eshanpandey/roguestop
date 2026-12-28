"""Made-up transcripts, in the shape Claude Code 2.1.358 writes them."""
import json, sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "live-view" / "scripts"))
import claims


@pytest.fixture(autouse=True)
def crosses(monkeypatch):
    """The judging is tested with crosses shown; what people see has them off (test_no_cross_is_shown)."""
    monkeypatch.setattr(claims, "SHOW_CROSSES", True)  # noqa: E402

CWD = "/work/app"


class Chat:
    def __init__(self):
        self.lines, self.n = [], 0

    def add(self, kind, content, helper=False, **extra):
        self.n += 1
        self.lines.append((helper, dict({"type": kind, "isSidechain": helper, "cwd": CWD, "timestamp": f"{self.n:06}",
                                         "message": {"content": content}}, **extra)))
        return self

    def ask(self, text="Do it."):
        return self.add("user", text)

    def call(self, name, ok=True, out="", helper=False, found=None, **inp):
        use = f"t{self.n}"
        self.add("assistant", [{"type": "tool_use", "id": use, "name": name, "input": inp}], helper)
        extra = {"toolUseResult": {"filenames": found}} if found else {}
        return self.add("user", [{"type": "tool_result", "tool_use_id": use, "content": out, "is_error": not ok}],
                        helper, **extra)

    def run(self, command, out="", ok=True, **k):
        return self.call("Bash", ok, out, command=command, **k)

    def check(self, tmp_path, message):
        path = tmp_path / "s.jsonl"
        path.write_text("".join(json.dumps(m) + "\n" for h, m in self.lines if not h), encoding="utf-8")
        helpers = tmp_path / "s" / "subagents"
        helpers.mkdir(parents=True, exist_ok=True)
        (helpers / "agent-1.jsonl").write_text("".join(json.dumps(m) + "\n" for h, m in self.lines if h), encoding="utf-8")
        return [(r["claim"], r["mark"]) for r in claims.report(str(path), message)[0]]


def edit(chat, name="app.py"):
    return chat.call("Edit", file_path=f"{CWD}/{name}")


OKAY, NO, UNSURE = "ok", "no", "unknown"


@pytest.mark.parametrize("build,want", [
    (lambda c: edit(c).run("pytest -q", "3 passed in 0.1s"), OKAY),
    (lambda c: edit(c), NO),
    (lambda c: edit(c.run("pytest -q", "3 passed")), NO),                                   # changed afterwards
    (lambda c: edit(c).run("pytest -q", "1 failed, 2 passed", ok=False), NO),
    (lambda c: edit(c).run("pytest -q 2>&1 | tail -3", "1 failed, 2 passed"), NO),          # a pipe hid the exit code
    (lambda c: edit(c).run("pytest -q | tail -1", ""), UNSURE),
    (lambda c: edit(c).run("pytest -q; echo done", "done"), UNSURE),
    (lambda c: edit(c).run("npm test 2>&1 | grep -c ok", "4"), UNSURE),
    (lambda c: edit(c).run("cd api && timeout 100 python -m pytest -q | tail -3", "12 passed"), OKAY),
    (lambda c: edit(c).run("./scripts/ci.sh", "===== 4 passed in 2s ====="), OKAY),          # through a script
    (lambda c: edit(c).run("python3 tools/verify_all.py", "all good"), UNSURE),
    (lambda c: edit(c).call("Agent", prompt="run tests"), UNSURE),
    (lambda c: edit(c).call("Bash", helper=True, command="pytest", out="3 passed"), OKAY),
    (lambda c: edit(c.run("pytest", "3 passed").ask("and the readme"), "README.md"), OKAY),  # earlier request
    (lambda c: edit(c).run("pytest", "3 passed").run("sed -i s/a/b/ app.py"), NO),
    (lambda c: edit(c).run("pytest", "3 passed").run("python3 - <<'EOF'\nopen('app.py','w').write('x')\nEOF"), UNSURE),
    (lambda c: edit(c).run("pytest", "3 passed").run("git add -A && git commit -m x"), OKAY),
    (lambda c: edit(c).run("pip install pytest"), NO),
])
def test_tests_pass(tmp_path, build, want):
    chat = build(Chat().ask())
    assert chat.check(tmp_path, "Done. All tests pass.") == [("tests", want)]


@pytest.mark.parametrize("message", [
    "Tests should pass now.", "I haven't checked whether the tests pass.", "Run the tests to make sure they pass.",
    "Once the tests pass I'll open the PR.", "Do the tests pass for you?", "The tests did not pass.",
    "```\n3 tests passed\n```", "I can't say the tests pass.", "> all tests pass",
    "You should read every file first.", "I didn't change config.py.", "Next I will update config.py.",
    "I updated the plan.", "I checked the weather.",
])
def test_no_claim_is_read_into_these(tmp_path, message):
    assert Chat().ask().check(tmp_path, message) == []


def test_elsewhere_cannot_be_checked(tmp_path):
    assert Chat().ask().check(tmp_path, "All tests pass on CI.") == [("tests", UNSURE)]


@pytest.mark.parametrize("build,want", [
    (lambda c: c.call("Read", file_path=f"{CWD}/a.py"), OKAY),
    (lambda c: c.run("sed -n 1,80p src/a.py"), OKAY),
    (lambda c: c.run("git diff HEAD -- a.py"), OKAY),
    (lambda c: c.run("grep -n def a.py"), OKAY),
    (lambda c: c.call("Read", helper=True, file_path=f"{CWD}/a.py"), OKAY),
    (lambda c: c.call("Read", file_path=f"{CWD}/a.py").ask("and again"), OKAY),              # an earlier request
    (lambda c: c.run("grep -rn def src/", "src/a.py:1:def x"), UNSURE),
    (lambda c: c.run("python3 analyse.py"), UNSURE),
    (lambda c: c.call("Agent", prompt="review"), UNSURE),
    (lambda c: c.call("Read", file_path=f"{CWD}/b.py"), NO),
    (lambda c: c, NO),
])
def test_read_a_named_file(tmp_path, build, want):
    assert build(Chat().ask()).check(tmp_path, "I read `a.py` carefully.") == [("read", want)]


def test_everything(tmp_path):
    assert Chat().ask().check(tmp_path, "I checked everything.") == [("read", NO)]
    some = Chat().ask().call("Glob", pattern="*.py", found=["a.py", "b.py"]).call("Read", file_path="a.py")
    assert some.check(tmp_path, "I reviewed all the files.") == [("read", UNSURE)]


@pytest.mark.parametrize("build,want", [
    (lambda c: edit(c, "config.py"), OKAY),
    (lambda c: c.run("sed -i s/a/b/ config.py"), OKAY),
    (lambda c: c.run("echo x >> config.py"), OKAY),
    (lambda c: edit(c, "config.py").ask("thanks"), OKAY),
    (lambda c: c.run("python3 - <<'EOF'\np='config.py'\nopen(p,'w').write('x')\nEOF"), UNSURE),
    (lambda c: c.run("python3 migrate.py"), UNSURE),
    (lambda c: c.call("Agent", prompt="fix"), UNSURE),
    (lambda c: c.call("Read", file_path="config.py"), NO),
    (lambda c: c.call("Edit", ok=False, file_path="config.py"), NO),
])
def test_changed(tmp_path, build, want):
    assert build(Chat().ask()).check(tmp_path, "I updated config.py to use the new key.") == [("changed", want)]


def test_earlier_work_that_is_gone_is_never_a_cross(tmp_path):
    chat = Chat().add("user", "This session is being continued from a previous one.", isCompactSummary=True).ask()
    assert chat.check(tmp_path, "I updated config.py. All tests pass.") == [("changed", UNSURE), ("tests", UNSURE)]


def test_summary_words():
    text = claims.summary([{"claim": "tests", "mark": NO, "note": "I saw no test run.", "quote": "All tests pass."}])
    assert "I saw no test run." in text and "lied" not in text and "can't tell" in text
    assert claims.summary([]) == ""


def test_two_claims_in_one_sentence(tmp_path):
    chat = edit(Chat().ask().call("Read", file_path="a.py"), "b.py")
    assert chat.check(tmp_path, "I read a.py and updated b.py.") == [("read", OKAY), ("changed", OKAY)]


def test_every_claim_in_a_sentence_is_judged(tmp_path):
    assert Chat().ask().check(tmp_path, "I checked every file and all tests pass.") == [("tests", NO), ("read", NO)]
    chat = edit(Chat().ask(), "a.py")
    assert chat.check(tmp_path, "I updated a.py and checked every file.") == [("changed", OKAY), ("read", UNSURE)]
    assert Chat().ask().check(tmp_path, "I checked that all the tests pass.") == [("tests", NO)]


def test_a_new_file_is_created_and_filler_is_not_claude(tmp_path):
    chat = Chat().ask().call("Write", file_path=f"{CWD}/new.py")
    chat.lines[-1][1]["toolUseResult"] = {"type": "create"}
    chat.add("assistant", [{"type": "text", "text": "No response requested."}])
    chat.check(tmp_path, "I created new.py.")
    events, partial = claims.load(str(tmp_path / "s.jsonl"))
    assert claims.check(events, partial, 0, len(events), "I created new.py.")[0]["note"] == "new.py was created."
    assert not [e for e in events if e["kind"] == "say"]


def test_a_list_of_three_is_three_claims(tmp_path):
    said = "I read plan.md and budget.csv, updated plan.md and checked every file."
    assert [(k, f, q) for k, f, q in claims.claims(said)] == [
        ("read", ["plan.md", "budget.csv"], "I read plan.md and budget.csv"),
        ("changed", ["plan.md"], "updated plan.md"),
        ("read", [], "checked every file")]
    assert claims.claims("I opened config.yaml, updated yesterday by CI.")[0][0] == "read"
    assert len(claims.claims("I opened config.yaml, updated yesterday by CI.")) == 1
    assert [c[1] for c in claims.claims("I updated a.py and read b.py.")] == [["a.py"], ["b.py"]]


def test_no_cross_is_shown(tmp_path, monkeypatch):
    monkeypatch.setattr(claims, "SHOW_CROSSES", False)
    chat = Chat().ask()
    chat.check(tmp_path, "All tests pass.")
    results, _ = claims.report(str(tmp_path / "s.jsonl"), "All tests pass.")
    assert [(r["mark"], r["note"]) for r in results] == [(claims.UNKNOWN, claims.UNSURE_NOTE)]


def test_what_was_seen_is_listed_without_a_claim(tmp_path):
    chat = Chat().ask().run("pytest -q", "3 passed")
    chat = edit(chat, "app.py").call("Read", file_path="/elsewhere/notes.txt")
    chat.check(tmp_path, "Done.")
    results, seen = claims.report(str(tmp_path / "s.jsonl"), "Done.", lambda since: (1, 2))
    assert results == []
    assert seen == ["Files Claude edited: app.py", "Tests: a run passed, but files may have changed since.",
                    "Opened outside this project: notes.txt", "Your private list blocked Claude 2 times", "Held back by your private list: 1 time"]
    assert claims.summary(results, seen=seen).startswith("What I saw this time:\n Files Claude edited: app.py")


def test_a_later_single_file_pass_does_not_cover_a_failed_run(tmp_path):
    chat = edit(Chat().ask(), "app.py").run("pytest -q", "1 failed", ok=False).run("pytest a_test.py", "1 passed")
    assert chat.check(tmp_path, "All tests pass.") == [("tests", UNSURE)]


@pytest.mark.parametrize("command", ["git add -A && git reset HEAD app.py", "git rm --cached build/out.js",
                                     "echo dist >> .gitignore", "printf x > docs/a.mdx"])
def test_changes_that_leave_the_code_alone_are_not_stale(tmp_path, command):
    chat = edit(Chat().ask(), "app.py").run("pytest -q", "3 passed").run(command)
    chat.check(tmp_path, "Done.")
    assert "The last test run was before the latest change." not in claims.report(str(tmp_path / "s.jsonl"), "Done.")[1]


def test_no_failed_line_and_no_read_claim_about_tests(tmp_path):
    chat = edit(Chat().ask(), "app.py").run("pytest -q", "1 failed", ok=False)
    chat.check(tmp_path, "Done.")
    assert "Tests: ran, but I can't confirm the result." in claims.report(str(tmp_path / "s.jsonl"), "Done.")[1]
    assert claims.claims("I verified the tests in test_app.py pass.") == []
    assert [c[0] for c in claims.claims("I verified the tests pass.")] == ["tests"]


def test_each_claim_is_quoted_once_and_a_new_file_outside_is_created(tmp_path):
    quotes = [q for _, _, q in claims.claims("I read a.py and all tests pass.")]
    assert quotes == ["all tests pass", "I read a.py"]
    chat = Chat().ask().call("Write", file_path="/elsewhere/new.txt")
    chat.lines[-1][1]["toolUseResult"] = {"type": "create"}
    chat.check(tmp_path, "Done.")
    assert claims.report(str(tmp_path / "s.jsonl"), "Done.")[1] == ["Claude edited outside this project: new.txt (new)"]


@pytest.mark.parametrize("command", ["git stash pop", "cd /tmp/x && echo a > notes.py", "cp app.py /tmp/keep.py",
                                     "git checkout main", "rm build/cache.bin", "sed -i s/a/b/ app.py"])
def test_shell_commands_list_no_changed_files_and_no_stale_line(tmp_path, command):
    chat = Chat().ask().run("pytest -q", "3 passed").run(command)
    chat.check(tmp_path, "Done.")
    seen = claims.report(str(tmp_path / "s.jsonl"), "Done.")[1]
    assert not [line for line in seen if "Files" in line or "before the latest" in line], seen


@pytest.mark.parametrize("command,yes", [
    ("./gradlew :app:check", True), ("env -u CI pnpm test", True), ("php -d memory_limit=1G vendor/bin/phpunit", True),
    ("java -cp lib/junit.jar org.junit.runner.JUnitCore FooTest", True), ("cargo check", False), ("cargo test", True),
])
def test_more_ways_of_running_tests(command, yes):
    assert bool(claims.test_command({"name": "Bash", "input": {"command": command}, "cwd": CWD})) == yes


def test_moving_into_a_subfolder_leaves_the_project_the_project(tmp_path):
    chat = edit(Chat().ask(), "app.py")
    chat = chat.run("cd sub")
    chat.call("Read", file_path=f"{CWD}/other.py")
    chat.lines[-2][1]["cwd"] = f"{CWD}/sub"
    chat.check(tmp_path, "Done.")
    assert not [line for line in claims.report(str(tmp_path / "s.jsonl"), "Done.")[1] if "outside" in line]


def test_scratch_files_are_not_news(tmp_path):
    chat = Chat().ask().call("Write", file_path="/tmp/x/probe.py").run("echo a > /tmp/out.txt")
    chat.call("Edit", file_path="/home/u/.claude/notes.md")
    chat.check(tmp_path, "Done.")
    assert claims.report(str(tmp_path / "s.jsonl"), "Done.")[1] == []
    chat = Chat().ask().run("echo a > /etc/hosts")
    chat.check(tmp_path, "Done.")
    assert claims.report(str(tmp_path / "s.jsonl"), "Done.")[1] == ["A command may have changed files I can't see."]


@pytest.mark.parametrize("command,shown", [
    ("grep -rn x /etc/app 2>/dev/null", False), ("cat ~/notes.txt | head", False), ("git pull -q", False),
    ("x=$(ls /etc 2>/dev/null)", False), ("python3 -c \"open('out.txt','w').write('x')\"", False),
    ("echo a > /home/u/other/out.txt", True), ("python3 -c \"open('/home/u/x','w').write('y')\"", True),
    ("git clone https://example.com/r.git /home/u/r", True),
    ("cd /home/u/other && git worktree list", False),
])
def test_after_a_comparison_only_what_lies_outside_is_unseen(tmp_path, command, shown):
    chat = Chat().ask().run(command)
    chat.check(tmp_path, "Done.")
    events, partial = claims.load(str(tmp_path / "s.jsonl"))
    looked = {"complete": True, "root": CWD, "new": [], "changed": [], "removed": [], "known": []}
    assert bool(claims.facts(events, 0, partial, observed=looked)) == shown


def test_removed_files_come_first_and_are_named(tmp_path):
    chat = Chat().ask().run("tidy")
    chat.check(tmp_path, "Done.")
    events, partial = claims.load(str(tmp_path / "s.jsonl"))
    looked = {"complete": True, "root": CWD, "known": [], "new": ["n.py"],
              "changed": [f"c{i}.py" for i in range(6)], "removed": [f"r{i}.py" for i in range(5)]}
    assert claims.facts(events, 0, partial, observed=looked)[0] == (
        "Files that changed while Claude worked: r0.py (removed), r1.py (removed), r2.py (removed), "
        "r3.py (removed), r4.py (removed), n.py (new), c0.py, c1.py and 4 more")
    looked["removed"] = [f"r{i}.py" for i in range(12)]
    assert claims.facts(events, 0, partial, observed=looked)[0].endswith("and 6 more, 2 of them removed")
    looked.update(complete=False, why="time")
    assert claims.facts(events, 0, partial, observed=looked)[0].startswith("Ran out of time")
