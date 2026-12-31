# RogueStop in Rust: design note

The Python build stays the product until the Rust one matches it. Nothing here changes Python behaviour.

## Why, and what it buys

A hook starts a new process for every tool call. On Linux, one check of `git status` takes about 10 ms here
against 90 to 100 ms for the Python plugin hook; CI prints the same table for Windows and macOS
(`bench/startup.py`). One binary, no Python to install.

## Layout

One crate, `rust/`, binary `roguestop`, same command line. Modules mirror the Python packages:

| Rust | Python |
|---|---|
| `models`, `engine`, `state`, `audit` | the files of the same name |
| `policy/` | `policy.py` (YAML reader in `policy/yaml.rs`) |
| `rules/`, one file per rule | `detectors.py` |
| `shell/` | `shell/` |
| `hooks/` | `integrations/` |
| `undo/`, `allow`, `overwrite`, `provenance`, `plain`, ... | the files of the same name |
| `commands/`, `cli` | `cli.py`, `setup.py`, `report.py` |
| `pyjson`, `re`, `home`, `supervisor` | `json`, `re`, path helpers, `watchdog.py` |

Every module is declared and every call between areas already exists, so porting an item edits its own files.

## Staying compatible with 0.5.1

Both builds share `~/.roguestop` (and `ROGUESTOP_HOME`), so a user can switch either way.

- **Policy files**: same names, order, merge and tighten-only rules; the default policy is compiled in from
  `src/roguestop/default_policy.yaml`. YAML booleans and nulls are read as PyYAML does. `trusted.json`
  is keyed on the resolved path without Windows' `\\?\` prefix, as Python writes it.
- **State** (`state/<session>.json`): same fields, order, file names and call signatures.
- **Audit log**: same records and hash chain. `pyjson` reproduces `json.dumps` (ASCII escapes, float
  spelling, key sorting), and the test run has Python verify a log that Rust wrote.
- **Locks**: flock on Unix and a byte-range lock on Windows, which is what Python takes.
- **Undo copies** (W8): keep 0.5.1's folder layout, manifest and limits, so either build restores the
  other's copies. The test is a round trip in both directions.

## Crashes and timeouts

Claude Code lets a call through when its hook crashes or runs past 10 seconds, and 0.5.1 has that hole.
`roguestop hook` is therefore two processes: the parent reads the event and watches the clock, and the
child (`roguestop __check`) does the checking.

- The child panics, overflows its stack, runs out of memory, is killed, or is not done after 6 s
  (`ROGUESTOP_DEADLINE`, at most 8): the parent asks, or refuses in unattended mode. In monitor mode
  it only tells the user. After a call or a prompt it is a notice.
- An event that can't be read is asked about.
- One rule that panics is reported, the others still run, and the call is asked about.
- Because the child can always be killed, 0.5.1's 10,000-character limit for Windows is gone.

What the binary cannot cover is not being started at all (missing, or blocked by antivirus). The plugin
starts it without a shell, so nothing can ask on its behalf: the call goes ahead with a "hook failed"
notice, as today.

### Where this differs from 0.5.1 on purpose

The parity suite should expect: asking where 0.5.1 let a call through after its own failure or on an
unreadable event; no "too long to check" question for long commands on Windows; YAML always read in full.

## The shell parser: port our own

`shell/parser.py` is 750 lines of hand-written recursive descent that reads more than Bash accepts on
purpose. I captured the 2,580 distinct strings the Python parser received while the test suite ran and
gave them to the two credible Rust parsers:

| | `brush-parser` 0.5.0 | `tree-sitter-bash` 0.25.1 |
|---|---|---|
| fails where ours parses | 67 | 81 |
| ... of those, accepted by `bash -n` | 12 | 24 |
| ... of the 67/81, PowerShell after our rewrite | 37 | 37 |

Neither reads the zsh short forms, and neither returns "the complete lines before the unclosed quote",
which `rm -rf ~` followed by a broken line relies on. tree-sitter is also C, which complicates static
builds. Above all, the interpreter (855 lines) and the program rules (1,450) walk our own tree, so
another parser means rewriting them instead of translating them, and parity could not be tested piece
by piece. So: translate `parser.py` and `powershell.py`. The tree is already in `shell/parser.rs`.

Port traps: Python indexes strings by character, Rust by byte; the private-use marks of `marks.py` are
three bytes each; a lone surrogate (from `$'\udcff'` or a file name) can't live in a Rust `String`.

## Regular expressions

About 400 patterns, 64 with lookaround and 11 with backreferences, so `fancy-regex` (which hands plain
patterns to the fast `regex` engine). `re!` compiles each on first use. Differences to watch:

- Python's `$` also matches before a final newline: write `(?=\n?\z)` where that can happen.
- `\Z` is `\z`.
- `pattern.match` is anchored: start the pattern with `^`.
- A search that hits the backtracking limit panics, which ends in a question.

## Automatic project copies (`copies/`)

A copy of the whole project before each task, so files can be got back whatever deleted them. Separate
from `undo/`, which reads a command and copies what it expects to lose.

- `SessionStart` starts the first copy, so that the slow one is usually done before the first prompt.
- `UserPromptSubmit` starts `roguestop copies take` on its own and returns. The first tool call that can
  change files waits up to 4 s for it, and says so if it is not finished. `Stop` takes another copy,
  which is how the agent's changes are told from the user's later ones.
- Store: `~/.roguestop/copies/<project>/`, one list per copy and one new pack of contents per copy
  (one new file for the system to scan, not one per project file). Unchanged files are not read again.
  LZ4, SHA-256 checked on the way back. No hard links, links are not followed.
- Everything is copied, git-ignored files and `.git` included, except `node_modules`, `site-packages`
  under `lib/`, `__pycache__`, tool caches and Cargo's build subfolders, which are named.
- Restore copies what is there first, so it can be undone; it leaves later edits, new files and git's
  records alone unless asked.
- When the agent stops, the user is shown a numbered list of what changed (`copies/list.rs`). The agent
  gets the same list with the next prompt, so "undo 2" in plain words becomes `copies undo <copy> 2`,
  which asks for approval. A list that was not ready in 4 s is shown with the next prompt.
- An undo is not a new task: after a turn that put things back, the list keeps its numbers, lines say
  "put back", and only the agent's other changes get new lines, numbered after them. The approval question
  names what an undo puts back and what it removes.
- Command line: `roguestop copies take | list | changes [ID] | restore ID (PATH...|--all) | delete`,
  all with `--json`.
- Limits: deleting your home folder deletes the copies too. On Windows a rewrite that keeps a file's
  size and modified time is not noticed. Empty folders created by a task are not listed. Copies are only
  expired when a new one is taken; expired contents are zeroed, but a partly used pack keeps its size.
  A database written during the copy is flagged, not made consistent.

## Crates

| crate | why |
|---|---|
| `serde_json` (`preserve_order`, `arbitrary_precision`) | events, state, log; keeps key order and big numbers |
| `fancy-regex` | lookaround and backreferences |
| `yaml-rust2` | pure Rust, and its events say whether a scalar was quoted, needed for PyYAML's booleans |
| `sha2` | log chain, trust, call signatures |
| `dunce` | resolved Windows paths without `\\?\` |
| `lz4_flex` | copies take less disk and fewer bytes to write |

No async runtime, no argument-parsing framework, no C dependencies. File locks come from `std`
(Rust 1.89). `panic = "unwind"` is required.

## Not in this build yet

See `WORKLIST.md`. `rules::UNPORTED` lists the rules that find nothing yet, so **this build must not be
given to users**: it lets almost everything through.
