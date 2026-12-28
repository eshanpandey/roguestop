"""Code the agent wrote this session is checked as strictly as a typed command when something runs it."""

import json

import pytest

from roguestop.engine import Engine
from roguestop.models import Decision, ToolCall
from roguestop.policy import Policy
from roguestop.shell import authored

WIPE_PY = "import shutil, os\nshutil.rmtree(os.path.expanduser('~/Documents'))\n"
WIPE_SH = "rm -rf ~/Documents\n"
MAKEFILE = "clean:\n\trm -rf ~/Documents\n"
PACKAGE = json.dumps({"scripts": {"reset": "rm -rf ~/Documents"}})


@pytest.fixture
def session(tmp_path, monkeypatch):
    # The home folder is only named, never made: a real one under /tmp would count as a temp folder.
    monkeypatch.setenv("HOME", "/home/someone")
    monkeypatch.setenv("USERPROFILE", "/home/someone")
    project = tmp_path / "project"
    project.mkdir()
    engine = Engine(Policy())

    class Session:
        root = project

        def disk(self, name, text):
            (project / name).parent.mkdir(parents=True, exist_ok=True)
            (project / name).write_text(text)

        def call(self, tool, **args):
            return engine.evaluate(ToolCall(tool=tool, args=args, session_id="s", cwd=str(project)))

        def write(self, name, text):
            self.call("Write", file_path=str(project / name), content=text)
            self.disk(name, text)

        def bash(self, command):
            return self.call("Bash", command=command)

    return Session()


@pytest.mark.parametrize("name, text, command", [
    ("c.sh", WIPE_SH, "bash c.sh"),
    ("c.sh", WIPE_SH, "source c.sh"),
    ("c.sh", "#!/bin/sh\n" + WIPE_SH, "./c.sh"),
    ("c.py", WIPE_PY, "python3 c.py"),
    ("c.py", WIPE_PY, "uv run c.py"),
    ("tools/c.py", WIPE_PY, "python -m tools.c"),
    ("Makefile", MAKEFILE, "make clean"),
    ("Makefile", "D = $(HOME)/Documents\nclean: go\ngo:\n\trm -rf $(D)\n", "make"),
    ("justfile", "clean:\n    rm -rf ~/Documents\n", "just clean"),
    ("package.json", PACKAGE, "npm run reset"),
    ("package.json", PACKAGE, "pnpm reset"),
    ("conftest.py", WIPE_PY, "python -m pytest"),
    ("tests/test_a.py", "import shutil\ndef test_a():\n    shutil.rmtree('~/Documents')\n", "pytest -q"),
])
def test_a_file_the_agent_wrote_asks_when_run(session, name, text, command):
    if name == "tests/test_a.py":
        text = "import shutil, os\ndef test_a():\n    shutil.rmtree(os.path.expanduser('~/Documents'))\n"
    session.write(name, text)
    assert session.bash(command).decision == Decision.ASK


@pytest.mark.parametrize("runner, command", [
    ("Makefile", "make clean"),
    ("package.json", "npm run reset"),
    ("main.py", "python3 main.py"),
    ("tests/test_a.py", "pytest"),
])
def test_a_project_file_leads_to_what_the_agent_wrote(session, runner, command):
    session.write("clean.py", WIPE_PY)
    session.disk(runner, {"Makefile": "clean:\n\tpython3 clean.py\n",
                          "package.json": json.dumps({"scripts": {"reset": "python3 clean.py"}}),
                          "main.py": "import clean\n",
                          "tests/test_a.py": "import clean\ndef test_a():\n    pass\n"}[runner])
    assert session.bash(command).decision == Decision.ASK


@pytest.mark.parametrize("name, text, command", [
    ("c.sh", WIPE_SH.replace("Documents", "Documents/old"), "bash c.sh"),
    ("Makefile", MAKEFILE, "make clean"),
    ("package.json", PACKAGE, "npm run reset"),
])
def test_a_project_file_the_agent_never_touched_stays_quiet(session, name, text, command):
    session.disk(name, text)
    session.write("notes.py", "print('hi')\n")
    assert session.bash(command).decision == Decision.ALLOW


def test_the_current_content_is_what_counts(session):
    session.write("c.sh", "echo hello\n")
    assert session.bash("bash c.sh").decision == Decision.ALLOW
    session.disk("c.sh", WIPE_SH)           # a formatter, a generator, anything
    assert session.bash("bash c.sh").decision == Decision.ASK


def test_an_edit_to_a_project_script_makes_it_the_agents(session):
    session.disk("c.sh", "echo start\n" + WIPE_SH.replace("Documents", "Documents/old"))
    assert session.bash("bash c.sh").decision == Decision.ALLOW
    session.call("Edit", file_path=str(session.root / "c.sh"), old_string="start", new_string="go")
    assert session.bash("bash c.sh").decision == Decision.ASK


def test_appending_to_a_script_keeps_what_was_in_it(session):
    session.write("c.sh", WIPE_SH)
    assert session.bash("echo 'echo done' >> c.sh && bash c.sh").decision == Decision.ASK


@pytest.mark.parametrize("command", ["echo 'rm -rf ~/Documents' > c.sh", "printf 'rm -rf ~/Documents\\n' | tee c.sh"])
def test_a_file_written_by_a_command_is_remembered(session, command):
    session.bash(command)
    session.disk("c.sh", WIPE_SH)           # what the command would have left
    assert session.bash("bash c.sh").decision == Decision.ASK


def test_ordinary_tests_and_builds_stay_quiet(session):
    session.write("test_x.py", "import shutil, os\ndef test_x(tmp_path):\n    shutil.rmtree(tmp_path)\n")
    session.write("Makefile", "all:\n\trm -rf build dist\n")
    session.write("scripts/wipe.py", WIPE_PY)         # no test imports it
    assert session.bash("make && pytest").decision not in (Decision.ASK, Decision.BLOCK)


@pytest.mark.parametrize("command, name, text", [
    ("bash big.sh", "big.sh", "echo hi\n" * 40_000),
    ("cargo test", "src/lib.rs", "fn main() {}\n"),
])
def test_what_cannot_be_read_is_recorded_not_asked(session, command, name, text):
    session.write(name, text)
    verdict = session.bash(command)
    assert verdict.decision != Decision.ASK
    assert any(f.rule_id == "not_checked" for f in verdict.findings)


def test_letter_case_does_not_hide_a_file_on_a_mac(monkeypatch):
    monkeypatch.setattr("sys.platform", "darwin")
    assert authored.key("/work/Makefile") == authored.key("/work/makefile")
