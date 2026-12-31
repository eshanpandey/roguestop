#!/usr/bin/env python3
"""Claude Code hook entry point for the RogueStop plugin.

Runs on the standard library alone: it loads the roguestop package bundled
with the plugin (src/), so `/plugin install` needs no pip step. PyYAML, if
present, is used for policy files; without it a simple YAML subset is read.
If RogueStop's own code fails or can't load, it asks before a tool call (and
refuses it in unattended mode). With no Python 3.10 the call goes ahead, and
the user is told at each prompt that nothing is being checked.
"""

import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.environ.get("CLAUDE_PLUGIN_ROOT") or os.path.dirname(HERE)
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(ROOT, "src"))

import find_python  # noqa: E402


EXPECT = sys.argv[1] if len(sys.argv) > 1 else ""     # hooks.json names the event before a tool call


def read_stdin_event():
    try:
        return json.loads(sys.stdin.read().lstrip(u"\ufeff"))
    except ValueError:
        return {}


def unprotected(why):
    """Allow the call, but say so where the user sees it (stderr of a passing hook is hidden)."""
    sys.stderr.write("roguestop: {0}; allowing call\n".format(why))
    event = read_stdin_event()
    if isinstance(event, dict) and event.get("hook_event_name") == "UserPromptSubmit":
        json.dump({"systemMessage": why}, sys.stdout)
    sys.exit(0)


if not find_python.ensure():
    unprotected(find_python.TOO_OLD)

try:
    from roguestop.integrations.claude_code import run_hook
    from roguestop.textio import utf8_stdio
except Exception as exc:
    why = "RogueStop is NOT protecting this session: it could not load ({0}).".format(exc)
    event = read_stdin_event()
    name = event.get("hook_event_name") if isinstance(event, dict) else None
    if (name or EXPECT) == "PreToolUse":
        import runpy        # by path: importing the package is what just failed
        answer = runpy.run_path(os.path.join(ROOT, "src", "roguestop", "broken.py"))["answer"]
        json.dump(answer("It could not load: {0}".format(str(exc)[:200]), event), sys.stdout)
        sys.exit(0)
    if name == "UserPromptSubmit":
        json.dump({"systemMessage": why}, sys.stdout)
    sys.stderr.write("roguestop: {0}\n".format(why))
    sys.exit(0)

utf8_stdio()
sys.exit(run_hook(expect=EXPECT))
