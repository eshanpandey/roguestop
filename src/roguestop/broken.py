"""What to answer when RogueStop itself fails: ask, or refuse when nobody is there to answer.

The hook also runs this file on its own when everything else has failed, so it imports nothing from
RogueStop and has to stay simple enough for any Python.
"""

import io
import json
import os
import re
import sys

READ_ONLY = ("Read", "Glob", "Grep", "LS", "NotebookRead", "TodoRead", "TodoWrite")    # let through, so the problem can be looked into
STOPPED = "It stopped part way through."
_UNATTENDED = re.compile(r"^unattended[ \t]*:[ \t]*(true|yes)[ \t]*(#.*)?\r?$", re.I | re.M)
_PROJECT_FILES = (".roguestop.yaml", ".roguestop.yml", "roguestop.yaml", ".agentguard.yaml", ".agentguard.yml", "agentguard.yaml")


def unattended(cwd=None):
    """RogueStop's own reading of its policy may be what broke, so this looks for the one line it needs."""
    if os.environ.get("ROGUESTOP_UNATTENDED", "").strip().lower() not in ("", "0", "false", "no", "off"):
        return True
    home = os.path.expanduser("~")
    own = os.environ.get("ROGUESTOP_HOME") or os.environ.get("AGENTGUARD_HOME") or os.path.join(home, ".roguestop")
    files = [os.environ.get("ROGUESTOP_POLICY"), os.path.join(own, "policy.yaml")]
    folder = os.path.abspath(cwd or os.getcwd())
    while True:
        files += [os.path.join(folder, name) for name in _PROJECT_FILES]
        if os.path.dirname(folder) == folder:
            break
        folder = os.path.dirname(folder)
    for path in files:
        try:
            if path and os.path.isfile(path):
                with io.open(path, encoding="utf-8-sig", errors="replace") as f:
                    if _UNATTENDED.search(f.read(1 << 20)):
                        return True
        except (IOError, OSError, ValueError):
            pass
    return False


def turn_off():
    if os.environ.get("CLAUDE_PLUGIN_ROOT"):
        return "To turn RogueStop off, type /plugin disable roguestop@roguestop, press Esc to close the menu, then type /reload-plugins."
    return "To turn RogueStop off, run `roguestop uninstall` in your own terminal."


def answer(why, event=None, unattended_on=False):
    """The JSON to print for a tool call that could not be checked. `event` is empty if it could not be read."""
    event = event if isinstance(event, dict) else {}
    message = "RogueStop itself has a problem, so this was not checked. " + why
    if event.get("tool_name") in READ_ONLY:
        return {"systemMessage": "{0} It only reads, so it goes ahead. {1}".format(message, turn_off())}
    if unattended_on or unattended(event.get("cwd")):
        decision = "deny"
        message = ("RogueStop itself has a problem, so it could not check this. Nobody is there to ask (unattended mode), "
                   "so it is refused. {0} Trying again will not help. {1}").format(why, turn_off())
    else:
        decision = "ask"
        message += "\nYes runs it unchecked. No stops it.\n" + turn_off()
    return {"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": decision,
                                   "permissionDecisionReason": message}}


def main():
    """For the hook command, after `roguestop_hook.py` itself did not finish."""
    try:
        event = json.loads(sys.stdin.read().lstrip(u"\ufeff"))
    except Exception:       # usually already read by the run that failed
        event = {}
    sys.stdout.write(json.dumps(answer(STOPPED, event)))


if __name__ == "__main__":
    main()
