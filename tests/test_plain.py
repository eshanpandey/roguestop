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
    ({"status": "none", "why": ["the disk is full"]}, "could not be copied first (the disk is full)"),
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
