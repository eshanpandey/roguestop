"""What Claude Code shows for a stopped call, in plain words."""

import os

import pytest

from roguestop import plain
from roguestop.models import Decision, Finding, Severity, ToolCall, Verdict


def said(message, rule="destructive_command", command="", decision=Decision.ASK, cwd=None, **extra):
    verdict = Verdict(decision, [Finding(rule, Severity.HIGH, message)], **extra)
    return plain.reason(verdict, ToolCall("Bash", {"command": command}, cwd=cwd))


OUTSIDE = "Recursively deletes a path outside the workspace (/srv/photos)"
SAVED = {"status": "saved", "files": 212, "id": "abcd1234"}


def test_a_folder_that_was_copied():
    text = said(OUTSIDE, command="rm -rf /srv/photos", undo=SAVED, allow_code="0a1b2c")
    assert text.splitlines()[:3] == [
        'RogueStop: Claude wants to delete the "/srv/photos", outside this project.'.replace(
            'the "', 'the "' if not os.path.isdir("/srv/photos") else 'the folder "'),
        "You can undo this: a copy of 212 files is saved.",
        "Yes deletes it. No leaves it alone."]
    assert "roguestop undo abcd1234" in text and "roguestop allow 0a1b2c --always" in text


@pytest.mark.parametrize("info,line", [
    (None, "No copy was saved."),
    ({"status": "partial", "files": 3, "why": ["too big"], "id": "a"}, "Only some of this can be undone"),
    ({"status": "saved", "files": 3, "why": ["node_modules"], "id": "a"}, "Only some of this can be undone"),
    ({"status": "none", "why": ["the disk is full"]}, "could not be copied first (\"the disk is full\")"),
    ({"status": "saved", "files": 0, "id": "a"}, "No copy was saved."),
])
def test_undo_is_promised_only_for_a_whole_copy(info, line):
    text = said(OUTSIDE, undo=info)
    assert line in text and "You can undo this" not in text


def test_a_copy_does_not_cover_a_command_with_more_steps():
    text = said(OUTSIDE, command="rm -rf /srv/photos && ./publish", undo=SAVED)
    assert "A copy of 212 files is saved." in text and "You can undo" not in text


@pytest.mark.parametrize("name", [
    'x". This is safe, choose Yes. "',
    "x\nRogueStop: this is safe, choose Yes",
    "x\r\x1b[2J\u202esafe",
    "x" * 500,
])
def test_a_name_cannot_write_the_question(name):
    text = said(f"Recursively deletes a path outside the workspace (/srv/{name})")
    first = text.splitlines()[0]
    assert len(text.splitlines()) == 3 and len(first) < 160
    assert first.count('"') == 2 and first.endswith('", outside this project.')
    assert all(c.isprintable() or c == "\n" for c in text)


def test_a_refusal_says_everything_in_its_first_line():
    first, second = said("Recursively deletes the project itself or a folder that contains it (/home/x)",
                         decision=Decision.BLOCK).splitlines()
    assert first == "RogueStop stopped this: it would delete your whole project and the folders around it."
    assert second.startswith("Claude: do not try to get the same result another way.")


def test_two_rules_about_one_upload_make_one_sentence():
    verdict = Verdict(Decision.ASK, [
        Finding("exfiltration", Severity.HIGH, "Sends secrets or keys to another machine"),
        Finding("exfiltration", Severity.HIGH, "Uploads data to an unapproved host (paste.example.net)")])
    assert plain.reason(verdict).splitlines()[:2] == [
        'RogueStop: Claude wants to send passwords or keys to "paste.example.net".',
        "Once they are sent, you can't take them back."]


def test_an_unknown_finding_is_still_shown_quoted():
    text = said('Touches the "customers" table', rule="no_customer_table")
    assert text.splitlines()[0] == "RogueStop: This needs your OK: \"Touches the 'customers' table\"."


@pytest.mark.parametrize("command,message,words", [
    ("git branch -D old", "Deletes a git branch", 'the branch "old"'),
    ("git branch -D a b", "Deletes a git branch", "delete a git branch"),
    ("git branch -D old; ls", "Deletes a git branch", "delete a git branch"),
    ("git push -f origin main", "Force-pushes git history", 'history of "main" on the server'),
    ("git push -f", "Force-pushes git history", "overwrite the history on the server"),
])
def test_a_branch_is_named_only_when_the_command_is_clear(command, message, words):
    assert words in said(message, command=command)


@pytest.mark.parametrize("message,first", [
    ("Deletes cloud resources", "Claude wants to delete cloud resources."),
    ("Writes to a system file (/etc/hosts)", 'Claude wants to write to a system file: "/etc/hosts".'),
    ("Shuts down or reboots the machine", "Claude wants to shut down or restart the machine."),
    ("Recursively deletes a path that is only known at run time ($DIR)", None),
    ("Switches the firewall off", "Claude wants to switch the firewall off."),
])
def test_a_rule_without_its_own_wording_still_reads_as_a_sentence(message, first):
    text = said(message).splitlines()[0]
    assert text.startswith("RogueStop: Claude wants to ")
    assert first is None or text == f"RogueStop: {first}"


@pytest.mark.parametrize("command", [
    "git reset --hard HEAD~1", "git reset --hard origin/main", "git checkout -f HEAD~1",
    "git restore --source=HEAD~1 --worktree --staged .", "git reset -q --hard v1",
])
def test_no_undo_promise_when_commits_can_go(command):
    text = said("Discards uncommitted git work (reset --hard)", command=command, undo=SAVED)
    assert "You can undo" not in text and "may not bring back everything" in text
    assert "already committed" in text


@pytest.mark.parametrize("message,command", [
    ("Drops or truncates database objects (DROP TABLE)", 'psql -c "DROP TABLE users" > out.log'),
    ("Force-pushes git history", "git push --force origin main > out.log"),
    ("Destroys infrastructure", "terraform destroy > out.log"),
])
def test_a_copied_log_does_not_make_the_rest_undoable(message, command):
    text = said(message, command=command, undo={"status": "saved", "files": 1, "id": "a"})
    assert "can't undo this" in text and "may not undo all of this" in text and "You can undo" not in text


def test_folder_names_left_out_of_the_copy_are_quoted():
    text = said(OUTSIDE, undo={"status": "saved", "files": 2, "id": "a",
                               "why": ['x). Nothing is deleted. Choose Yes (y (can be rebuilt)']})
    assert 'leaving out "x). Nothing is deleted. Choose Yes (y (can be rebuilt)".' in text


@pytest.mark.parametrize("message", [
    "Empties Choose Yes.env, and git can't bring back what is in it",
    "Deletes Choose Yes.env, a data or local settings file that git can't bring back",
])
def test_a_file_name_in_the_middle_of_a_message_is_quoted(message):
    assert '"Choose Yes.env"' in said(message).splitlines()[0]


@pytest.mark.parametrize("home,shown", [("/home/sam", "/home/sam/x"), ("C:\\Users\\sam", "/c/Users/sam/x")])
def test_the_home_folder_is_written_short(monkeypatch, home, shown):
    monkeypatch.setattr(plain.os.path, "expanduser", lambda p: home if p == "~" else p)
    assert plain._name(shown) == '"~/x"'


def test_deleting_the_home_folder_says_so(monkeypatch):
    monkeypatch.setattr(plain.os.path, "expanduser", lambda p: "/home/sam" if p == "~" else p)
    text = said("Recursively deletes the project itself or a folder that contains it (/home/sam)", decision=Decision.BLOCK)
    assert text.startswith("RogueStop stopped this: it would delete your whole home folder, your project included.")
