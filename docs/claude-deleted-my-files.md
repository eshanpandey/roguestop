# Claude deleted my files

Work through this from the top. You do not need any particular tool installed. It also applies to most of what other coding agents delete, except the two Claude Code sections.

*Last checked 30 December 2026. See [what was tried and what was not](#what-was-tried).*

## In the first minute

1. **Stop the agent.** Press `Esc`. Leave the window and the session open: you may want rewind. Do not run `/clear` or `claude purge`, and do not delete `.claude`.
2. **Stop writing to that disk.** Do not install, build, download or "tidy up" on it. Deleted data can be overwritten by anything new.
3. **Check your cloud sync** (OneDrive, iCloud Drive, Dropbox, Google Drive). Pause it, then look in the service's website for deleted files. A synced folder may have passed the delete on.
4. **Do not let anyone "fix" it with `git reset`, `git checkout`, `git clean` or `git gc`.**
5. **Write down** what is missing, when it happened, and the command that did it.
6. **Copy two folders to another drive:** what is left of your project (including its hidden `.git` folder) and Claude's data folder. Try the steps below on the copies where you can.

Claude's data folder is `~/.claude` on Mac and Linux and `%USERPROFILE%\.claude` on Windows. Copy it before you start a new Claude Code session: by default Claude Code [deletes transcripts and file snapshots older than 30 days](https://code.claude.com/docs/en/claude-directory).

## Where to look, in order

The order is our judgement of what most often helps after an agent's delete.

| | Windows | Mac | Linux |
| --- | --- | --- | --- |
| 1 | [Git](#git) | [Git](#git) | [Git](#git) |
| 2 | [Rewind](#claude-code-rewind) | [Rewind](#claude-code-rewind) | [Rewind](#claude-code-rewind) |
| 3 | [OneDrive or other cloud](#cloud-sync) | [iCloud or other cloud](#cloud-sync) | [Cloud](#cloud-sync) |
| 4 | [File History](#windows-file-history) | [Time Machine](#mac-time-machine) | [Snapshots, open files](#linux) |
| 5 | [Claude's logs](#claudes-session-logs) | [Claude's logs](#claudes-session-logs) | [Claude's logs](#claudes-session-logs) |
| 6 | [Editor history](#editor-history) | [Editor history](#editor-history) | [Editor history](#editor-history) |
| 7 | [Recycle Bin](#recycle-bin-and-trash) | [Trash](#recycle-bin-and-trash) | [Trash](#recycle-bin-and-trash) |
| 8 | [Recovery software](#recovery-software) | [Recovery software](#recovery-software) | [Recovery software](#recovery-software) |

Also ask: is there another copy? A remote such as GitHub, a teammate, another computer, an email attachment, a deployed server.

## Git

Only works for things git was given. Run these in your **copy** of the project.

```
git status
git reflog
```

**Files deleted but the deletion not committed.** List them, then restore the ones you want by name. Restoring a file that still exists throws away its uncommitted changes.

```
git ls-files --deleted
git restore -- path/to/file
```

**The deletion was committed.** Find that commit, then take the file from the commit before it (`~1`).

```
git log --diff-filter=D --oneline -- path/to/file
git restore --source=COMMIT~1 -- path/to/file
```

**Commits lost to `git reset --hard` or a deleted branch.** Find the old commit in `git reflog` and give it a branch ([how](https://git-scm.com/book/en/v2/Git-Internals-Maintenance-and-Data-Recovery)):

```
git branch rescue COMMIT
```

**A dropped stash, or files you had `git add`ed but never committed.**

```
git fsck --lost-found
```

This writes what it finds into `.git/lost-found/`. Files land in `other/` without their names, so search them by their contents. A dropped stash is in `commit/`: check each with `git show ID` (stashes are titled `WIP on ...`), then `git stash apply ID`.

Act soon: git [removes unreferenced objects](https://kernel.org/pub/software/scm/git/docs/git-gc.html) in time, some after two weeks.

**Git cannot help** with files that were never added: new files removed by `git clean`, and ignored files such as `.env` or local data.

## Claude Code rewind

In the session (or after `claude --resume`), run `/rewind`, pick a point before the damage and choose **Restore code**. It can overwrite later edits, so copy the folder first. [What it covers](https://code.claude.com/docs/en/checkpointing):

- Files Claude changed with its editing tools, even if a shell command changed or removed them afterwards.
- **Not** files that only shell commands touched, and usually not edits by subagents.
- Not symlinks or hard links, and only while the snapshots are kept (30 days by default).

## Cloud sync

Look on the website, not only in the folder.

- **OneDrive:** [recycle bin](https://support.microsoft.com/en-us/onedrive/restore-your-onedrive-files), 30 days on personal accounts and 93 on work or school by default. Microsoft 365 subscribers can also roll the whole OneDrive back.
- **iCloud Drive:** [Recently Deleted (30 days), then Data Recovery at icloud.com/recovery](https://support.apple.com/en-us/111763).
- **Dropbox:** [Deleted files](https://help.dropbox.com/delete-restore/recover-deleted-files-folders), 30 to 365 days depending on your plan.
- **Google Drive:** [Trash, 30 days](https://support.google.com/drive/answer/14933051).

## Windows File History

Only if it was [turned on](https://support.microsoft.com/en-us/windows/7bf065bf-f1ea-0a78-c1cf-7dcf51cc8bfc) before the loss. In File Explorer, open the folder that held the files, right-click it, choose **Restore previous versions**, pick a version and use **Restore to...** to put it somewhere else. Plain **Restore** replaces what is there and cannot be undone.

## Mac Time Machine

If Time Machine is on, your Mac also keeps [hourly snapshots for 24 hours](https://support.apple.com/102154) on its own disk when there is room, so try it even without the backup drive. Open the folder that held the files, open Time Machine, go back in time, select the files and [click Restore](https://support.apple.com/guide/mac-help/mh11422). The hourly snapshots expire, so do this today.

## Linux

- If you set up backups or snapshots (Btrfs, ZFS, Timeshift), check that they include your home folder, then copy the files out of them.
- If a program **still has a deleted file open**, you can copy it while that program keeps running:

```
ls -l /proc/*/fd 2>/dev/null | grep '(deleted)'
cp /proc/PID/fd/NUMBER /path/on/another/drive/name
```

## Claude's session logs

Claude Code saves each conversation as a `.jsonl` file under `projects` in its data folder. It holds what Claude **wrote**, the old and new text of its **edits**, and what it **read**. It does not hold files Claude never opened, and this is no way to get back photos or other non-text files.

**Without installing anything:** find which logs mention the file, then open them in an editor and search for its name or a line you remember. Line breaks appear as `\n`.

Windows (PowerShell):

```
Get-ChildItem "$env:USERPROFILE\.claude\projects" -Recurse -Filter *.jsonl | Select-String -SimpleMatch "report.py" -List | ForEach-Object Path
```

Mac and Linux:

```
grep -rlF "report.py" ~/.claude/projects
```

**With Python:** save the script below as `find_in_claude_logs.py` on another drive, then run it with part of the file's name, a **new** output folder on another drive, and your copy of the `projects` folder:

```
python find_in_claude_logs.py report.py E:\recovered E:\claude-copy\projects
```

On Mac and Linux use `python3` and your own paths. It saves every version and fragment it finds, named by time. It does not rebuild the final file: start from the latest full `written` or `read` copy and apply later edits by hand. A `read` copy may be only part of a file.

<details>
<summary>find_in_claude_logs.py</summary>

```python
import json, os, re, sys
from pathlib import Path

if len(sys.argv) not in (3, 4):
    sys.exit("use: python find_in_claude_logs.py NAME-OR-PART-OF-PATH OUTPUT-FOLDER [LOG-FOLDER]")
def plain(p):
    return p.lower().replace("\\", "/")

wanted, out = plain(sys.argv[1]), Path(sys.argv[2])
logs = Path(sys.argv[3]) if len(sys.argv) == 4 else Path.home() / ".claude" / "projects"
found = 0

def save(path, when, kind, text):
    global found
    found += 1
    name = re.sub(r"[^A-Za-z0-9._-]+", "_", path)[-60:]
    stamp = re.sub(r"[^0-9T]", "", when)
    out.mkdir(parents=True, exist_ok=True)
    with open(out / f"{name}__{stamp}__{found}__{kind}.txt", "x", encoding="utf-8", errors="replace", newline="") as f:
        f.write(text)

for log in logs.rglob("*.jsonl"):
    calls = {}
    for line in open(log, encoding="utf-8", errors="replace"):
        try:
            row = json.loads(line)
            blocks = row["message"]["content"]
            when = row.get("timestamp", "")
        except (ValueError, KeyError, TypeError):
            continue
        for b in blocks if isinstance(blocks, list) else []:
            if not isinstance(b, dict):
                continue
            if b.get("type") == "tool_use":
                args = b.get("input") or {}
                path = str(args.get("file_path", ""))
                if wanted not in plain(path):
                    continue
                if b.get("name") == "Write":
                    save(path, when, "written", args.get("content", ""))
                elif b.get("name") == "Edit":
                    save(path, when, "edit-before", args.get("old_string", ""))
                    save(path, when, "edit-after", args.get("new_string", ""))
                elif b.get("name") == "Read":
                    calls[b.get("id")] = path
            elif b.get("type") == "tool_result" and b.get("tool_use_id") in calls:
                text = b.get("content")
                if isinstance(text, list):
                    text = "".join(p.get("text", "") for p in text if isinstance(p, dict))
                if b.get("is_error") or not text:
                    continue
                text = text.split("<system-reminder>")[0]
                text = re.sub(r"(?m)^ *\d+(\t|\u2192)", "", text)
                save(calls[b["tool_use_id"]], when, "read", text)

print(f"{found} pieces saved in {out}" if found else "nothing found in these logs")
```

</details>

## Editor history

VS Code: open the Command Palette and run [**Local History: Find Entry to Restore**](https://dev.to/sodhuumendsanaaoss/vs-code-has-been-keeping-old-copies-of-your-files-here-is-where-they-are-and-where-they-stop-3526). It holds versions saved in the editor (50 per file by default, and large files may have none), so it may not include what the agent wrote from a terminal.

## Recycle Bin and Trash

Look, but do not be surprised if it is empty. `rm` (including in Git Bash), PowerShell's `Remove-Item`, `del` and `rmdir /s` do not use it.

## Recovery software

The last resort, and often a disappointing one. On most modern SSDs, deleted data is cleared soon after deletion (TRIM) and no software can bring it back.

**If the files are irreplaceable, stop here:** shut the computer down and ask a data recovery service before trying anything. Installing software on the same disk can destroy what is left.

- **Windows:** Microsoft's [Windows File Recovery](https://support.microsoft.com/en-us/help/4538642). The destination must be a **different drive**:

  ```
  winfr C: E: /regular /n \Users\YOURNAME\Documents\project\
  ```

- **Any system:** [PhotoRec](https://www.cgsecurity.org/testdisk_doc/photorec.html), saving to a different drive. It loses file names and folders.

## When the files are gone

If all of these are true, assume they are gone: never added to git, no cloud or backup copy, not changed by Claude's editing tools, not in the session logs, not in the Recycle Bin or Trash, and recovery software or a service finds nothing.

Deleted databases and cloud resources are not covered here: contact the provider quickly and ask about their backups.

## Afterwards

Turn on File History, Time Machine or another backup to a second drive. Commit often and push. Give the agent only the folder and the passwords it needs.

[RogueStop](https://github.com/eshanpandey/roguestop) is a free tool that cannot recover anything deleted before you installed it. Version 0.5.1 asks before or blocks some destructive commands, and copies files before some commands that delete, overwrite or reset them, so that `roguestop undo` can put them back. It saves nothing before your own scripts, `make`, `pytest` or `npm run`, has [size and time limits](CONFIGURATION.md#undo), and is not a backup.

## What was tried

Everything here used made-up files in temporary folders.

- **Windows Server 2025 (Command Prompt and PowerShell), macOS 15 and 26 (bash and zsh), and Linux with git 2.43:** every git recovery above, and the `git clean` limit.
- **The same Windows and Mac machines:** the script and the search commands, on a small log made in Claude Code's format. On Windows, `rm` in Git Bash, `Remove-Item`, `del` and `rmdir /s` all skipped the Recycle Bin. On macOS, `rm` skipped the Trash.
- **Real saved Claude Code session logs, on Linux:** an earlier version of the script. All 13 files written under the name searched for came back identical.
- **Linux only:** copying a deleted file that was still open.
- **Not tried, taken from the linked documentation:** rewind, cloud restores, Windows File History, Mac Time Machine, editor history, restoring from the Recycle Bin or Trash, and all recovery software. Windows desktop editions were not tested.
