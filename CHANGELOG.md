# Changelog

## 0.5.2

### Added

* `/roguestop:undo` in the plugin lists saved copies and shows the command that restores one.

### Changed

* In Claude Code, when RogueStop's own code crashes or the plugin can't load, it now asks before a call that isn't just reading, and refuses it in unattended mode. It used to let the call through. No working Python, a slow start and a pip install that can't load still let calls run.
* The README and descriptions lead with undo. Limits and results moved to `docs/`, and there is a privacy notice.

## 0.5.1

### Fixed

Undo could say a copy was saved and still miss your file. That is fixed for these cases:

* A folder that also held a Python environment (made with `python -m venv .`) or a `CACHEDIR.TAG` file. Installed packages and caches are still left out, and the question now tells you so.
* A command that moved a file and then deleted or replaced it.
* A command that changed folders and went back (`popd`, `cd -`).
* Git commands that write over files git does not track, such as `git checkout -f`.

`roguestop undo` itself is safer too. A full disk no longer leaves half a file behind, replacing many files is no longer cut off after one second, files with very long names can be restored, and it no longer says every file is unchanged when one could not be restored.

### Changed

* Writing a web page or stylesheet that links to Google Fonts no longer asks.
* Releases are now built and published with tighter checks. Nothing changes in how RogueStop works.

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
