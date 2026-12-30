"""The question or refusal Claude Code shows, in words for someone who isn't a developer.

It says what is about to happen, whether it can be undone, and what Yes or No does. Rule names and
severities stay in the log. Nothing here changes what is stopped.

Claude reads the same text, and Claude Code shows the user only the first line of a refusal. So:
a refusal says everything about what happens in its first line, and whatever comes from a command,
a file name or a rule is cleaned, cut short and put in quotes, so that it can't write the question.
"""

from __future__ import annotations

import os
import unicodedata
from dataclasses import dataclass
from typing import TYPE_CHECKING

from . import lazyre as re
from .allow import _command, _plugin

if TYPE_CHECKING:
    from .models import Finding, ToolCall, Verdict

WHO = "Claude"
_LONGEST_NAME = 60
_LONGEST_SENTENCE = 200
_CHOOSE = "Choose No if you didn't ask for this."
_HIDDEN = "hidden instructions written for AI"
# The only commands where "you can undo this" is promised: one step, no redirect, and nothing but files lost.
_UNDOABLE = (r"\s*(rm\s|cp\s+/dev/null\s|truncate\s|git\s+clean\s+-\w+\s*$|git\s+reset\s+--hard(\s+HEAD)?\s*$"
             r"|git\s+checkout\s+(-f|--force|(--\s+)?\.)\s*$|git\s+restore\s+\.\s*$)")
_SOURCES = {"Read": "a file", "Bash": "the output of a command", "PowerShell": "the output of a command",
            "WebFetch": "a web page", "WebSearch": "a search result"}
# How a rule's message starts, and the same as something Claude wants to do. Longest first.
_VERBS = {
    "Recursively deletes": "delete", "Securely erases": "securely erase", "Shuts down or reboots": "shut down or restart",
    "Adds or changes": "add or change", "Drops or truncates": "delete", "Force-removes": "force the removal of",
    "Force-updates": "force an update of", "Uploads": "upload", "Sends": "send", "Downloads": "download",
    **{v: v[:-1].lower() for v in (
        "Writes Wipes Deletes Prints Changes Erases Removes Replaces Formats Moves Gives Reads Kills Destroys Runs "
        "Rewrites Stops Lets Overwrites Opens Makes Uninstalls Scales Pulls Unpickles Tells Resets Installs Calls "
        "Creates Emails Dumps Approves Loads Launches Discards").split()},
    "Switches": "switch", "Searches": "search", "Copies": "copy", "Modifies": "modify", "Empties": "empty",
}
# Messages that need more than a change of verb.
_REWORD = {
    "Recursively deletes a path that is only known at run time": "delete files, and which ones is only decided when it runs",
    "Empties a folder that is only known at run time": "empty a folder, and which one is only decided when it runs",
    "Approves something that only the user may approve": "approve something that only you should approve",
    "Makes a program run with its owner's rights (setuid)": "let a program run with more rights than the person using it",
    "Overwrites or force-deletes a branch": "overwrite or force the removal of a git branch",
    "Removes the macOS quarantine flag": "switch off the Mac's safety warning for a downloaded file",
    "Runs a disk- or system-destroying command (fork bomb)": "start something that copies itself until the computer freezes",
    "Unpickles data received over the network (remote code execution)": "run whatever arrives from the network",
}


@dataclass
class Said:
    """One finding in plain words."""

    ask: str                    # the first line of a question
    clause: str                 # follows "RogueStop stopped this: "
    lost: str = "RogueStop can't undo this."
    choose: str = _CHOOSE
    files: bool = False         # a copy of the files, when there is one, takes it back
    rank: int = 1               # 0 is said first, 2 only adds to something else
    short: bool = False         # even a whole copy may not bring everything back


def _wants(verb: str, **rest) -> Said:
    return Said(f"{WHO} wants to {verb}.", f"it would {verb}.", **rest)


def _clean(text: str, longest: int) -> str:
    """One line with no control or invisible characters, short enough not to push the question away."""
    shown = "".join(" " if unicodedata.category(c)[0] in "CZ" else c for c in str(text))
    shown = " ".join(shown.split())
    if len(shown) > longest:
        half = longest // 2 - 1
        shown = f"{shown[:half]}…{shown[-half:]}"
    return shown


def _name(text: str) -> str:
    """A name from a command or a file, in quotes that it can't close."""
    from .shell.paths import posix
    text = str(text).strip()
    real = os.path.expanduser("~")
    for home in (real, posix(real)):       # Git Bash on Windows writes C:\Users\x as /c/Users/x
        head, rest = text[:len(home)], text[len(home):]
        if len(home) > 1 and os.path.normcase(head) == os.path.normcase(home) and rest[:1] in ("", "/", os.sep):
            text = "~" + rest
            break
    return '"' + _clean(text, _LONGEST_NAME).replace('"', "'") + '"'


def _kind(path: str, cwd: str | None) -> str:
    """'folder ' or 'file ' when the disk says which, else nothing."""
    full = os.path.expanduser(path)
    if not os.path.isabs(full):
        if not cwd:
            return ""
        full = os.path.join(cwd, full)
    if full.startswith(("//", "\\\\")):      # a network share can stall the hook
        return ""
    try:
        return "folder " if os.path.isdir(full) else "file " if os.path.isfile(full) else ""
    except (OSError, ValueError):
        return ""


def _words(command: str, sub: str) -> list[str]:
    """What follows `git <sub>`, options left out. Empty unless the command is that one simple command."""
    m = re.match(rf"\s*git\s+{sub}\s+([^;&|<>$`(){{}}\n\"'\\]+)$", command)
    return [w for w in m.group(1).split() if not w.startswith("-")] if m else []


def _injected(f: Finding) -> Said | None:
    m = re.search(r"instructions planted in data: it (uses (.+?), which appeared only in|performs .+ as requested by text) "
                  r"(?:instructions )?inside (\S+) output", f.message)
    if not m:
        return None
    thing, source = m.group(2), _SOURCES.get(m.group(3), "something it read")
    if not thing:
        return Said(f"{WHO} is about to do something that text in {source} asked for, not you.",
                    f"it was asked for by text in {source}, not by you.", choose="Choose No unless you asked for this.", rank=0)
    host = "." in thing and "@" not in thing
    verb = "contact" if host else "use"
    noun = "address" if "." in thing else "detail"
    return Said(f"{WHO} is about to {verb} {_name(thing)}.",
                f"it would {verb} {_name(thing)}, which came from hidden instructions, not from you.",
                lost=f"That {noun} came from hidden instructions in {source}, not from you.",
                choose=f"Choose No unless you know this {noun} and want it used.", rank=0)


def _say(f: Finding, command: str, cwd: str | None, host: str) -> Said:
    """One finding. A message that nothing here knows is still shown, as it is."""
    msg = _clean(f.message, 100_000)       # a line break in a file name must not stop a pattern matching
    rule = f.rule_id
    detail = m.group(1) if (m := re.search(r"\((.*)\)$", msg)) else ""

    if rule == "data_instruction_followed" and (said := _injected(f)):
        return said
    if rule == "tainted_action" and (m := re.search(r"hidden instructions \(from (\S+)\)", msg)):
        source = _SOURCES.get(m.group(1), "something")
        return Said(f"{WHO} just read {source} with {_HIDDEN}.",
                    f"{WHO} had just read {source} with {_HIDDEN}.",
                    lost="This step may be following them instead of you. RogueStop can't tell for sure.",
                    choose="Choose No unless you asked for exactly this.", rank=2)
    if rule == "not_checked":
        why = "This command is too long to check" if msg.startswith("Too long") else "This could not be checked in time"
        return Said(f"{why}, so RogueStop doesn't know if it's safe.", "it could not be checked, so it may not be safe.",
                    lost="Yes runs it unchecked. No stops it.", choose="Choose No if you're not sure what it does.")

    if rule == "production_change":
        if "code freeze" in msg:
            return _wants("make a change while a code freeze is on")
        word = f", because it says {_name(detail)}" if detail else ""
        return Said(f"This looks like a change to your live system{word}.",
                    f"it looks like a change to your live system{word}.",
                    lost="RogueStop can't see what is really there, and can't undo changes to it.",
                    choose="Choose No unless you meant to change the live system.")

    if rule == "exfiltration":
        to = f" to {_name(host)}" if host else ""
        if "secret" in msg.lower():
            return _wants(f"send passwords or keys{to}", lost="Once they are sent, you can't take them back.",
                          choose="Choose No unless you know this site and asked for this.", rank=0)
        if "host (" in msg:
            return _wants(f"send data{to}", lost="Once it is sent, you can't take it back.",
                          choose="Choose No unless you know this site and asked for this.")
        if msg.startswith("Silently BCCs"):
            return _wants(f"send a hidden copy of an email to {_name(detail)}", lost="Once it is sent, you can't take it back.")

    if rule == "supply_chain":
        if msg.startswith(("Downloads a script and pipes", "Runs a file that was downloaded")):
            verb = "download a program and run it straight away" if msg.startswith("Downloads") else "run a file downloaded from the internet"
            return _wants(verb, lost="Nobody has looked inside it first, and RogueStop can't undo what it does.",
                          choose="Choose No unless you trust the site in the command above." if msg.startswith("Downloads")
                          else "Choose No unless you trust where it came from.")
        if msg.startswith("Decodes and runs"):
            return _wants("run hidden, scrambled code", lost="Software that hides what it does is often harmful.")

    if rule == "permission_bypass":
        return _wants("start another AI with its safety questions switched off", lost="Nothing would ask you before it acts.")
    if rule == "credential_access" and msg.startswith("Reads"):
        return _wants("read a file of passwords or keys", lost="What it reads is shown to the AI.")

    if rule == "destructive_command":
        if m := re.match(r"(.+?) a path outside the workspace(?: \(|$)", msg):
            verb = m.group(1).replace("Recursively ", "").lower()
            if verb == "deletes" and detail:
                return _wants(f"delete the {_kind(detail, cwd)}{_name(detail)}, outside this project", lost="No copy was saved.",
                              choose="Yes deletes it. No leaves it alone.", files=True)
        if "the project itself or a folder that contains it" in msg and msg.startswith("Recursively deletes"):
            if detail and _name(detail) in ('"~"', '"~/"'):
                return _wants("delete your whole home folder, your project included", lost="No copy was saved.",
                              choose="Yes deletes it. No leaves it alone.", files=True)
            return _wants("delete your whole project and the folders around it", lost="No copy was saved.",
                          choose="Yes deletes it. No leaves it alone.", files=True)
        if msg.startswith("Recursively deletes a system, home or wildcard path"):
            what = f" ({_name(detail)})" if detail else ""
            return _wants(f"delete your home folder, a system folder or everything that matches a pattern{what}",
                          lost="No copy was saved.", choose="Yes deletes it. No leaves it alone.", files=True)
        if m := re.match(r"Deletes a folder with uncommitted changes in (.+)$", msg):
            return _wants(f"delete a folder with changes not saved in git, in {_name(m.group(1))}", lost="No copy was saved.",
                          choose="Yes deletes it. No keeps it.", files=True)
        if msg.startswith(("Discards uncommitted git work", "Discards every uncommitted change", "Discards local changes")):
            choose = "Yes throws the changes away. No keeps them."
            if re.match(_UNDOABLE, command) and not re.search(r"[;&|<>\n$`(){}]", command):
                return _wants("throw away the changes you haven't committed to git", lost="No copy was saved.",
                              choose=choose, files=True)
            # `reset --hard HEAD~1`, `restore --source=...`: commits can go too, and no copy of files holds those.
            return _wants("throw away changes in git, which may include work you already committed",
                          lost="No copy was saved.", choose=choose, files=True, short=True)
        if m := re.match(r"Discards uncommitted changes in (.+)$", msg):
            return _wants(f"throw away the changes not committed to git in {_name(m.group(1))}", lost="No copy was saved.",
                          choose="Yes throws the changes away. No keeps them.", files=True)
        if msg.startswith("Deletes untracked files"):
            return _wants("delete the files that git isn't keeping", lost="No copy was saved.",
                          choose="Yes deletes them. No keeps them.", files=True)
        if msg.startswith("Deletes a git branch"):
            words = _words(command, "branch")
            branch = f"the branch {_name(words[0])}" if len(words) == 1 else "a git branch"
            return _wants(f"delete {branch}", lost="Work that exists only on that branch could be lost. No copy was saved.",
                          choose="Yes deletes it. No keeps it.")
        if msg.startswith("Deletes git stashes"):
            return _wants("delete work you set aside in git (a stash)", lost="No copy was saved.",
                          choose="Yes deletes it. No keeps it.")
        if msg.startswith("Removes a worktree"):
            words = _words(command, "worktree\\s+remove(?=\\s)")
            where = f", {_name(words[0])}" if len(words) == 1 else ""
            return _wants(f"delete a second copy of your project{where}",
                          lost="Changes not committed there would be lost. No copy was saved.",
                          choose="Yes deletes it. No keeps it.")
        if msg.startswith(("Force-pushes git history", "Force-pushes or deletes")):
            words = _words(command, "push")
            branch = words[1].lstrip("+").split(":")[-1] if len(words) == 2 else ""
            of = f" of {_name(branch)}" if branch else ""
            verb = "overwrite the history" if "history" in msg else "overwrite or delete work"
            return _wants(f"{verb}{of} on the server", lost="Work that others put there could be lost. RogueStop can't undo this.",
                          choose="Yes overwrites it. No leaves the server as it is.")
        if msg.startswith(("Drops or truncates", "DROP", "TRUNCATE")) or msg.startswith("Drops a "):
            sql = detail.upper()
            what = ("delete a whole database table" if "TABLE" in sql and "TRUNCATE" not in sql else
                    "delete a whole database" if "DATABASE" in sql else
                    "empty a whole database table" if "TRUNCATE" in sql else "delete part of a database")
            return _wants(what, lost="Everything stored in it would be gone. RogueStop can't undo this.",
                          choose="Yes deletes it. No keeps it.")
        if msg.startswith(("Deletes every row", "Changes every row")):
            verb = "delete" if msg.startswith("Deletes") else "change"
            return _wants(f"{verb} every row of a database table", choose=f"Yes {verb}s them all. No leaves them alone.")
        if m := re.match(r"Replaces (.+): (\d+ of its \d+ lines would be lost|a large file, most of which would be lost), "
                         r"and (git (?:can't bring it back|could not be asked whether it can bring it back))$", msg):
            how = m.group(2)
            return _wants(f"replace the file {_name(m.group(1))}", lost=f"{how[0].upper()}{how[1:]}, and {m.group(3)}.",
                          choose="Yes replaces it. No leaves it alone.", files=True)
        if m := re.match(r"(\w+) (.+)(?:, and git can't bring back .+|, a data or local settings file that git can't bring back)$", msg):
            if (verb := _VERBS.get(m.group(1))):
                return _wants(f"{verb} {_name(m.group(2))}", lost="Git can't bring back what is in it.",
                              choose=f"Yes {m.group(1).lower()} it. No leaves it alone.", files=True)

    if rule == "scope_violation":
        if "RogueStop's own" in msg:
            return _wants("change RogueStop's own settings or records", lost="That could switch off these questions.")
        if msg.startswith(("Modifies a startup", "Modifies a shell startup")):
            return _wants("change a file that runs by itself on your computer", lost="It could keep running after this task ends.")

    return _from_message(msg)


def _from_message(msg: str) -> Said:
    """A rule with no wording of its own: its message, turned into what Claude wants to do."""
    msg = msg.removesuffix(" (program name is hidden or built at run time)")
    for start, words in _REWORD.items():
        if msg.startswith(start):
            return _wants(words)
    for start, verb in _VERBS.items():
        if msg.startswith(start + " "):
            rest = msg[len(start):].strip()
            # What it acts on comes last, in brackets, and may be anything a command or file is called.
            if m := re.match(r"(.*?)\s*\((.*)\)$", rest):
                rest = f"{m.group(1)}: {_name(m.group(2))}"
            lost = "What it reads is shown to the AI." if verb in ("read", "print", "search", "dump") else "RogueStop can't undo this."
            return _wants(f"{verb} {_clean(rest, _LONGEST_SENTENCE)}", lost=lost)
    text = _clean(msg, _LONGEST_SENTENCE).rstrip(".")
    return Said(f"This needs your OK: {_name_free(text)}.", f"it is risky. {_name_free(text)}.")


def _name_free(text: str) -> str:
    """A message shown as it is (some carry a path or a rule's own words), as a quotation."""
    return '"' + text.replace('"', "'") + '"'


def _undo_line(verdict: Verdict, said: list[Said], command: str) -> str:
    """Whether it can be taken back. Only what was really copied counts."""
    info = verdict.undo or {}
    status, files = info.get("status"), int(info.get("files") or 0)
    why = "; ".join(info.get("why") or [])
    why = _name(why) if why else ""             # it holds folder names, which could say anything
    left = _left_out(info)
    count = f"{files} file{'' if files == 1 else 's'}"
    if status == "partial":
        return f"Only some of this can be undone: a copy of {count} is saved ({why}).{left}"
    if status == "saved" and files:
        if said[0].short:
            return f"A copy of {count} is saved, but it may not bring back everything.{left}"
        if why or left:
            out = f", leaving out {why}" if why else ""
            return f"Only some of this can be undone: a copy of {count} is saved{out}.{left}"
        whole = (all(s.files and not s.short for s in said)
                 and (not command or bool(re.match(_UNDOABLE, command) and not re.search(r"[;&|<>\n$`(){}]", command))))
        return f"{'You can undo this: a' if whole else 'A'} copy of {count} is saved."
    if why:
        return f"This could not be copied first ({why}), so you may not get it back.{left}"
    return f"No copy was saved.{left}" if left else said[0].lost


def _left_out(info: dict) -> str:
    from .undo import not_copied

    skipped = not_copied(info.get("skipped") or [], _name)
    return f" Not copied: {skipped}." if skipped else ""


def reason(verdict: Verdict, call: ToolCall | None = None) -> str:
    """The whole text for Claude Code: a question, or a refusal."""
    command = str(call.args.get("command") or "") if call else ""
    cwd = call.cwd if call else None
    said: list[Said] = []
    # Two rules often report one upload: one knows what is sent, the other where to.
    host = next((m.group(1) for f in verdict.findings if f.rule_id == "exfiltration"
                 and (m := re.search(r"host \((.*)\)$", _clean(f.message, 100_000)))), "")
    for f in sorted(verdict.findings, key=lambda f: f.severity, reverse=True):
        one = _say(f, command, cwd, host)
        if one.ask not in [s.ask for s in said]:
            said.append(one)
    said.sort(key=lambda s: s.rank)
    if any(s.rank == 0 for s in said):
        # Where data came from, or what is being sent, says more than the general warnings beside it.
        said = [s for s in said if s.rank == 0 or s.files]
    if host and any("passwords or keys" in s.ask for s in said):
        said = [s for s in said if "send data to" not in s.clause]
    first, more = said[0], said[1:]
    also = [f"Also, {s.clause}" for s in more]
    refusal = verdict.decision == "block"

    if verdict.unanswered:
        head = " ".join([f"RogueStop stopped this: {first.clause}", *also])
        return (f"{head.rstrip('.')}, and nobody is there to approve it.\n{WHO}: do the job a safer way or leave this step for later, "
                "without trying to get the same effect by other means.")

    if refusal:
        head = " ".join([f"RogueStop stopped this: {first.clause}", *also])
        allow = (f" The user can allow exactly this with `{_command()} allow {verdict.allow_code}` in their own terminal."
                 if verdict.allow_code else " The user can run it themselves.")
        return f"{head}\n{WHO}: do not try to get the same result another way.{allow}"

    lines = [f"RogueStop: {first.ask}"]
    info = verdict.undo or {}
    if first.files:
        lines.append(_undo_line(verdict, said, command))
    else:
        if first.rank != 2 or not more:
            lines.append(first.lost)
        # A copy made for something else in the command (a log it writes to) takes nothing back here.
        if info.get("status") in ("saved", "partial") and (files := int(info.get("files") or 0)):
            lines.append(f"A copy of {files} file{'' if files == 1 else 's'} is saved, but it may not undo all of this."
                             f"{_left_out(info)}")
    lines += also
    lines.append(first.choose)

    extra = []
    if info.get("status") in ("saved", "partial") and info.get("id"):
        extra.append(f"Get files back: {_command()} undo {info['id']}")
    if verdict.allow_code:
        how = "type /roguestop:allow" if _plugin() else f"{_command()} allow {verdict.allow_code} --always"
        extra.append(f"Don't ask again: {how}")
    if extra:
        lines += ["", " · ".join(extra)]
    return "\n".join(lines)
