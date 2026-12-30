---
description: List the copies RogueStop saved before files were deleted or overwritten
allowed-tools: Bash(python3:*), Bash(python:*)
---

Copies saved in the last 7 days:

!`python3 "${CLAUDE_PLUGIN_ROOT}/scripts/roguestop_lite.py" undo || python "${CLAUDE_PLUGIN_ROOT}/scripts/roguestop_lite.py" undo`

Show the user this list, newest last. For the one they mean (or the most recent), give the exact command to paste into their own terminal: the one printed in the last line of the list, with `<id>` replaced. Do not run it yourself: only a person can restore a copy, and RogueStop blocks agents that try. If nothing was saved, say so in one line, and that RogueStop saves nothing for deletes made inside scripts or test runs.
