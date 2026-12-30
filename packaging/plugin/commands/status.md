---
description: Show RogueStop's active mode, policy and where its audit log lives
allowed-tools: Bash(${CLAUDE_PLUGIN_ROOT}/native/roguestop:*)
---

!`"${CLAUDE_PLUGIN_ROOT}/native/roguestop" status`

Relay this status to the user. If there are WARNING lines, explain each in a sentence. Only the user can run `trust`, in their own terminal; never run it for them. Mention that `~/.roguestop/policy.yaml` sets the policy for every project, and that a project's `.roguestop.yaml` can only make it stricter until the user trusts it.
