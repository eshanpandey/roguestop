# Changelog

## Unreleased

### Fixed

* Undo skipped a whole folder when it held a Python virtual environment (`python -m venv .`) or a `CACHEDIR.TAG` file, your own files included, while saying a copy was saved. Now only the installed packages and real cache folders are left out, and the prompt says so.
* A command that moved a file and then deleted or overwrote it (`mv a b && rm b`) saved no copy of the file.
* `popd`, `cd -` and `$OLDPWD` were not followed, so undo could look in the wrong folder, say a copy was saved and miss the file.
* `git checkout -f`, `git switch -f`, `git checkout <commit> -- <path>`, `git restore --source` and `git read-tree --reset` now save untracked files too, since they can write over them.
* `roguestop undo`: a full disk no longer leaves half a file behind; replacing many files is no longer cut off by the hook's one-second limit; very long names can be replaced; and it no longer says every file is unchanged when one couldn't be restored.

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
