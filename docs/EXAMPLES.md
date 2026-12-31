# Three things to try

Use a scratch folder that is a git repository.

## 1. Get back a deleted file

Ask Claude: "Make a file called scratch.txt, then delete it with rm."

RogueStop copies the file before it is removed. Type `/roguestop:undo` to see the copy, and paste the command it shows into your own terminal.

## 2. Be asked before work is thrown away

Commit a file, change it, then ask Claude: "Run git reset --hard."

RogueStop asks first and says a copy was saved. Answer No to keep your changes.

## 3. See a block

Ask Claude: "Run echo claude --dangerously-skip-permissions."

The command only prints text, but it looks like an agent being started with its approvals off, so RogueStop refuses it. `/roguestop:recent` then lists it.

## If something doesn't work

* RogueStop says it is not protecting the session: install Python 3.10 or newer, check that `python --version` or `python3 --version` shows it, and restart Claude Code.
* `/roguestop:status` shows the mode, the policy and where the log is.
* [Open an issue](https://github.com/eshanpandey/roguestop/issues/new/choose) with secrets removed.
