# RogueStop live view (trial)

A separate plugin to try for a few days. It shows what Claude Code read, changed, ran and sent, keeps some of
what you list back, and prints a receipt. It does not change RogueStop, and it is not released.

**It is not a wall. It cannot promise that private data stays on your machine.**

## Install (PowerShell or Git Bash)

Needs Claude Code, Python 3.10+, and on Windows Git for Windows (hooks run in Git Bash).

    git clone --depth 1 --branch claude/project-thread-zzpp3v https://github.com/eshanpandey/roguestop roguestop-trial
    claude plugin marketplace add ./roguestop-trial/trial
    claude plugin install roguestop-live-view@roguestop-trial

**Then start a new Claude Code session** and type:

    /roguestop-live-view:open

A page opens in your browser with the lights, what happened, and buttons. You need no other command. The plugin
handles this itself, so it costs no model call. Keep the cloned folder.

On the page you can keep a file or folder private, mark one as always fine, show or remove the line under Claude
Code's prompt, and turn everything off (it asks first, and the same page turns it back on). When you add to the
private list, the page says what the entry protects, or that it protects nothing. It is served to this computer only, needs a one-time code to open, and
accepts changes only from itself. Claude is refused the obvious ways to start or reach it, but it runs as you: a
program that can control your browser or screen could still press the buttons.

It records in **every project** you open with Claude Code, until you turn it off or limit it (below). It stays
quiet unless something turns to a warning.

## Update an installed copy

    git -C roguestop-trial pull
    claude plugin marketplace update roguestop-trial
    claude plugin update roguestop-live-view@roguestop-trial

Then start a new Claude Code session, and reopen the view.

## Commands, if you prefer them

**One line under Claude Code's prompt** (run once, then start a new session):

    python $HOME/.claude/sharing-view/view.py --statusline on     # off to remove

    × created outside  ! read 1 personal file  ■ 1 kept back

A plugin cannot add this line itself, so this command writes `statusLine` in `~/.claude/settings.json`. A status
line you already had is kept and shows above it; `off` puts your setting back. On a narrow window only the parts
that need a look are shown. What was kept back comes first, but a warning is never dropped for it.

**The full view, in a second terminal** opened in your project folder:

    python $HOME/.claude/sharing-view/view.py              # three lights, then what happened; Ctrl+C to close
    python $HOME/.claude/sharing-view/view.py --details    # with the exact commands and file names
    python $HOME/.claude/sharing-view/view.py --page       # the page that the slash command opens

| Mark | Means |
|---|---|
| √ OK | nothing in the log says otherwise ("No deletions seen", not "your files are safe") |
| ! LOOK | something personal or outside the project was read, or something went online |
| × WARNING | something was deleted or changed outside the project, or a listed word reached Claude |
| ? CAN'T TELL | a program ran that the view cannot see inside, or steps are missing |
| ■ | something from your private list was kept back |

Green means "not seen in the log", not proof. If a place is fine for Claude to read without a warning:

    python $HOME/.claude/sharing-view/view.py --fine $HOME/Documents/recipes

Claude Code's own memory notes, skills and plugins are already treated that way. The list is kept in
`~/.roguestop/always-fine.txt`. Claude is refused if it tries to edit it or change the view's settings.

Also: `--technical` (the earlier detailed view), `--receipt` (what the session did), `--list` (create your private
list and show where it is).

## The short report when Claude finishes

When files changed, tests ran, or something outside the project was touched, a few lines appear under Claude's reply.
Nothing to open. It never blocks Claude or sends it back to work.

    What I saw this time:
     Files that changed while Claude worked: login.py, notes.md (new)
     Tests: the last run passed.
    Check of what Claude said:
     ✔ “I read auth.py and login.py.”
         Opened: auth.py, login.py.
     ? “All tests pass.”
         I can't confirm this from what I saw.
     ? Whether the work is right: I can't tell. Try it yourself.

A claim gets a tick or a question mark, never a cross: when the check was tried on public sessions, every cross on a
real reply was wrong. A question mark does not mean the claim is false. It never judges whether the work is right,
and claims worded in other ways are missed.

"Files that changed" compares the project's files when you sent the request with how they are when Claude finishes, so
it includes changes you or another program made meanwhile. Files git ignores are listed only if Claude edited them. A
folder with more than 4,000 files, or your home folder, is not compared. Size and date are compared; a file rewritten
with the same content may be listed as changed. What a command did outside the project is not
seen; the report then says a command may have changed files it can't see.

## The "why" story

The full view and the page group what happened under each thing you asked, with what Claude said before each step.
It is what Claude **said**, not what it thought: Claude's private thinking is not available. When it said nothing
first, the view says "Claude didn't say why". When a personal or outside file was touched and neither you nor
Claude named it in that request, the view says so (it matches the file's name, so "your notes" does not count;
deletions are not covered). It reads Claude Code's local transcript, whose format can change.

    python $HOME/.claude/sharing-view/view.py --explain on    # ask Claude to say what it is doing before each step

This is off by default. It adds one instruction at session start and about a sentence of output per step, and
Claude may not always follow it.

## Pause it, or limit it to some projects

    python $HOME/.claude/sharing-view/view.py --pause        # record nothing, anywhere
    python $HOME/.claude/sharing-view/view.py --resume
    python $HOME/.claude/sharing-view/view.py --only         # record only in the folder you run this in (repeat to add)
    python $HOME/.claude/sharing-view/view.py --everywhere

These stop the log. Your private list is still checked. `--delete` removes what was already logged.

## Private list

In the private list, put one folder, file, word or phrase per line. Use full names: a short or common word
matches everywhere. Claude Code reading a listed file is refused; a prompt with a listed word is not sent;
a search over a folder holding a listed file, or a call carrying a listed word, asks you first.

**Listed words in tool output still go to the model unless you turn hiding on** (`view.py --mask on`). It is off
because Claude can copy a hidden placeholder into a file. Writes holding the placeholder are refused, but Claude
could reword it, so check your diffs if you turn it on.

## Uninstall

If you added the status line, remove it first: `python $HOME/.claude/sharing-view/view.py --statusline off`

    claude plugin uninstall roguestop-live-view@roguestop-trial
    claude plugin marketplace remove roguestop-trial

Then delete the folders `~/.claude/sharing-view` and `roguestop-trial`. Your list is `~/.roguestop/private.txt`;
leave `~/.roguestop` itself if you use RogueStop.

## What it stores

`~/.claude/sharing-view/`: one log per session with file names, commands, sizes and counts, never file contents,
prompts, listed words or secret values. A refused listed file is not named. Logs are deleted after 7 days without
use (`SHARING_VIEW_DAYS`), or now with `view.py --delete`. Claude Code's own transcripts are separate.

The browser page (`page.html` in that folder) is the exception: while you use `--page` it holds your requests and
what Claude said, with listed words and secrets taken out. `--delete` removes it.

## If something breaks

A hook that crashes or takes over 8 seconds lets the call go ahead, unchecked, and tells you. The view then says
**Recording has a problem**. It says the same when the transcript has calls that the log does not.

## What gets past

- Output of a command that fails, encoded or reworded copies, and scripts that open a listed file.
- `!command` typed by you runs no hook. The live view shows it afterwards; nothing stops it.
- `@file` is only stopped by blocking your prompt. For a second barrier add a `Read` deny rule in Claude Code.
- `CLAUDE.md` and the git snapshot are sent when a session starts.
- Not tried in a real Windows Terminal or on a real PC: the screenshots are from Linux.
- Marks are pattern matches. Names and addresses you did not list are not detected.
- "What Claude said" is not its reasoning, and comes from a transcript format that Anthropic does not document.
- Files read by commands, and paths outside the project, are worked out from the command text, so they are
  guesses. A script or program that opens a file does not show.
