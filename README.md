# RogueStop

**Get back files your AI coding agent deleted.**

RogueStop saves a copy before a command your agent runs deletes or overwrites files, and asks you first, or blocks, when a command is dangerous. It is free, open source and runs on your machine, with no account and no API key. Don't count on a copy for [deletes made inside scripts or test runs](#limits).

<img src="https://raw.githubusercontent.com/eshanpandey/roguestop/main/docs/undo.gif" width="600" alt="Claude Code runs rm -rf data and the folder is gone. In a terminal, roguestop undo lists the saved copy, and restoring it brings back the three files.">

*Real Claude Code and RogueStop 0.5.1 with a scripted model, in bypass mode, so nothing asked first. Recorded with the [package install](#other-agents); with the plugin, `/roguestop:undo` shows the command to run.*

## Install

For Claude Code, paste this into your terminal, then restart Claude Code:

```bash
claude plugin marketplace add eshanpandey/roguestop && claude plugin install roguestop@roguestop
```

You need Python 3.10 or newer (the one that comes with macOS is older), and on Windows also [Git for Windows](https://git-scm.com/download/win).

**Try it:** ask Claude to make a file called `scratch.txt` and then delete it with `rm`. Type `/roguestop:undo`, and paste the command it shows into your own terminal. [More to try, and troubleshooting](https://github.com/eshanpandey/roguestop/blob/main/docs/EXAMPLES.md).

## What you get

* **Undo.** Before a command deletes, overwrites or resets files, RogueStop copies them, including files git can't bring back. Copies stay on your machine and are removed after 7 days (the next time a copy is saved or you run undo), within [size and time limits](https://github.com/eshanpandey/roguestop/blob/main/docs/CONFIGURATION.md#undo). RogueStop refuses when an agent tries to restore them.
* **A question before the risky ones,** in plain words: `git reset --hard`, `git push --force`, `terraform destroy`, `DROP TABLE`, `curl … | bash`, uploading your `.env`.
* **A block for the worst,** such as a delete that also matches your project folder, or starting an agent with its approvals off. Wrapping a command in `bash -c`, `python -c` or base64 doesn't hide it.
* **A log** of what it saw, on your machine.

[Every rule](https://github.com/eshanpandey/roguestop/blob/main/docs/RULES.md). Auto mode and sandboxes are worth keeping; RogueStop is one more layer that applies fixed rules you can read, with no model call.

## Limits

* **Undo is not a backup, and it misses things.** Don't count on a copy for deletes made inside scripts, test runs or programs RogueStop doesn't know. A file your agent overwrites whole is copied; small edits are not. Databases and cloud resources are not copied.
* **The blocker misses things too.** It reads commands; it doesn't run them. Someone who knows the rules can get around them, and it is not a sandbox.
* **Prompt injection is its weak spot:** it catches 21–44% of plainly worded ones.
* **A broken RogueStop doesn't always stop your agent.** In Claude Code, if its own code crashes, or the plugin can't load, it asks before anything that isn't just reading (in unattended mode it refuses). With no working Python, a pip or pipx install that can't load, a hook that takes over 10 seconds to start, or in other agents, commands still run.

[All known limits](https://github.com/eshanpandey/roguestop/blob/main/docs/LIMITS.md).

## How well does it work?

On 37 public data-loss reports it had not been run against, version 0.4.3 stopped **28**, and also stopped 2 of 37 similar ordinary calls. Later rules were written after seeing those reports, so we don't count their score as better detection. [All results and how to rerun them](https://github.com/eshanpandey/roguestop/blob/main/docs/RESULTS.md).

## What it runs and stores

The plugin runs its own Python code, included in this repository, on each prompt, tool call and tool result. It may run `git` to see what could be lost. It writes a log, session notes (including your recent prompts) and the undo copies to `~/.roguestop`. Copies are not encrypted and can hold secrets; delete that folder to remove everything.

By default it sends nothing over the network. If you turn on the [optional classifier](https://github.com/eshanpandey/roguestop/blob/main/docs/CONFIGURATION.md#optional-classifier-stage) in your own policy, tool output goes to the model you chose: a local one through Ollama, or Anthropic's API with your `ANTHROPIC_API_KEY`. [Privacy](https://github.com/eshanpandey/roguestop/blob/main/PRIVACY.md).

## Other agents

RogueStop also works with Codex, Gemini CLI, Copilot CLI, Cursor (not yet tried in a real Cursor), MCP clients and your own agents. [How to install for each](https://github.com/eshanpandey/roguestop/blob/main/docs/INTEGRATIONS.md).

```bash
pipx install roguestop && roguestop setup
```

Tests run on Linux, Windows and macOS. Linux is the best tried, Windows has been tried on one real PC, and macOS only in CI.

## More

* [Settings, undo, running unattended, update and uninstall](https://github.com/eshanpandey/roguestop/blob/main/docs/CONFIGURATION.md)
* **It stopped something you wanted?** Answer Yes to the prompt, or see [how to allow it](https://github.com/eshanpandey/roguestop/blob/main/docs/CONFIGURATION.md#when-it-stops-something-you-wanted).
* **It judged a command wrongly?** [Open an issue](https://github.com/eshanpandey/roguestop/issues/new/choose) with secrets removed. A deliberate bypass goes [here, privately](https://github.com/eshanpandey/roguestop/blob/main/SECURITY.md).
* [Contributing](https://github.com/eshanpandey/roguestop/blob/main/CONTRIBUTING.md) · Apache 2.0 · formerly [Agent Guard](https://github.com/eshanpandey/roguestop/blob/main/docs/CONFIGURATION.md#renamed-from-agent-guard)
