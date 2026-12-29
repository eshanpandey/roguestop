# Changelog

## Unreleased

### Changed

* These now run without a question: the agent writing a `.md`, `.rst` or `.adoc` document that mentions production (instruction files such as `CLAUDE.md`, `AGENTS.md` and `SKILL.md`, and code freezes, are unchanged), and a page or stylesheet linking to Google Fonts.

## 0.5.0

### Added

* **Undo.** Files are copied before a command deletes, overwrites or resets them, including files that `unzip` or `tar` would unpack over. `roguestop undo` puts them back.
* **Unattended mode.** `ROGUESTOP_UNATTENDED=1`, or `unattended: true` in your policy, refuses what would otherwise be a question.
* **Lost file content.** RogueStop asks before a `.env`, database, document or local settings file that git can't restore is replaced or deleted, before a file is emptied, before your own files in the home folder are overwritten, and before a folder with uncommitted edits is deleted.
* **Downloaded scripts.** Running a file downloaded earlier in the session asks.
* **MCP deletes.** Tools that delete a database, repository, bucket or many records ask.

### Changed

* In Claude Code, questions and refusals are in plain words: what is about to happen, whether it can be undone, and what Yes or No does. Rule names and severities are still in the log. What gets stopped is unchanged.
* These now run without a question: `git branch -d`, clearing a package manager's download cache, and `git restore <file>` when only the agent's own edits are lost.
* The question now says that answering Yes runs the call once, and a refusal shows how to allow it.
* Reading a web response in PowerShell to show its text is no longer treated as running it.

Earlier versions are described in the [GitHub releases](https://github.com/eshanpandey/roguestop/releases).
