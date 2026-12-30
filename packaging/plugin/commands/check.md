---
description: Ask RogueStop what it would do with a tool call, without running it
argument-hint: "<tool> <shell command or JSON input>"
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/native/roguestop:*)
---

The user wants to know how RogueStop would judge this tool call: $ARGUMENTS

Run it through the checker, without executing the call itself. The first word is the tool name (for example Bash, Write, WebFetch); the rest is a shell command or the tool input as JSON. Use:

`"${CLAUDE_PLUGIN_ROOT}/native/roguestop" check <tool> '<command or JSON>'`

Then explain the verdict (allow, flag, ask or block) and each finding in plain words.
