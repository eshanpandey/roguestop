---
description: Show how to let a tool call through that RogueStop stopped
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/native/roguestop:*)
---

Calls stopped in the last day, oldest first:

!`"${CLAUDE_PLUGIN_ROOT}/native/roguestop" allow`

Show the user this list and, for the most recent one (or the one they mean), the exact command to paste into their own terminal, once as it is and once with `--always`. Do not run it yourself: only a person can allow a call, and RogueStop blocks agents that try.
