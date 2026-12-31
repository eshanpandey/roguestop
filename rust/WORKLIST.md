# Remaining port

Sizes are lines of Python to translate. "Copies first" marks what is needed if the first release takes
automatic copies of the project before each task; "Parity" is what porting every current check needs
(everything except W12).

| item | what | your files | size | after | Copies first | Parity |
|---|---|---|---|---|---|---|
| W1 | Shell and PowerShell parser | `shell/parser.rs`, `shell/powershell.rs` | 1,050 | - | | yes |
| W2 | Interpreter, paths, marks, `analyse`, `Context::shell` | `shell/{interp,marks,paths,mod}.rs`, `rules/mod.rs` | 1,300 | tree in `parser.rs` (runs beside W1) | | yes |
| W8 | Undo: snapshots, restore, `roguestop undo` | `undo/`, `commands/undo.rs` | 1,200 | - for whole-folder copies; W2 for per-command copies | **yes, first** | yes |
| W9 | Allow codes and the full wording | `allow.rs`, `commands/allow.rs`, `plain.rs` | 620 | - | wording of notices only | yes |
| W10 | setup, install, doctor, trust, log, verify, tail, report, status, replay | `commands/{setup,log,trust}.rs` | 1,100 | - | **yes** (setup, doctor) | yes |
| W7 | Prompts and tool output: provenance, injection, session rules | `provenance.rs`, `rules/{result,tainted,runaway,data_instruction,acts_on_behalf}.rs` | 750 | - | | yes |
| W3 | Program rules and `destructive_command` | `shell/{programs,tables}.rs`, `rules/destructive.rs` | 1,900 | W1, W2 | | yes |
| W4 | git | `shell/git.rs`, `gitstate.rs` | 650 | W2 | git state, if copies use it | yes |
| W5a | Secrets and sending data out | `shell/secrets.rs`, `rules/{credential_access,exfiltration}.rs` | 600 | W2 | | yes |
| W5b | Code in other languages, downloads | `shell/{code,downloads}.rs`, `embedded.rs`, `rules/{supply_chain,unsafe_deserialization}.rs` | 1,200 | W2 | | yes |
| W6 | Overwrites, big deletes, scope, production | `overwrite.rs`, `precious.rs`, `big_deletes.rs`, `rules/{scope,production}.rs` | 600 | W2 | | yes |
| W11 | Cursor, Codex, Gemini, Copilot | `hooks/` | 600 | - | | yes |
| W12 | Later: MCP and API proxies, dashboard, classifier | `commands/serve.rs`, `hooks/mcp_proxy.rs`, new files | 1,700 | - | | no |

## Order

**If copies come first:** W8 (whole folder, taken on `UserPromptSubmit`, restorable), W10 (setup and
doctor), then the notices from W9. It also needs one small rule so that the agent cannot delete the
copies, which until W2/W3 exist can only cover file tools and a plain path match in commands.

**If parity comes first:**

1. W1 and W2 together: everything about commands waits for them.
2. Meanwhile W7, W9, W10, W11, W8 (none need the shell).
3. Then W3, W4, W5a, W5b, W6 in parallel.

## Plugin notes for W9 and W10 (from the packaging work)

- Accept `verify` and `tail` as well as `log verify` and `log tail`, like `scripts/roguestop_lite.py`; the slash
  commands also call `report --format md`, `status`, `check` and `allow`.
- When `CLAUDE_PLUGIN_ROOT` is set, "run roguestop allow/undo" must print the program's full path
  (see `_command()` in `allow.py`): the plugin puts nothing on PATH.

## Self-protection (done early, to be absorbed)

`rules/self_protect.rs` guards RogueStop's files and approvals. Its file-tool half is 0.5.1's and stays. Its
command half reads words, not a parsed command, so a path in a variable or wildcard gets past it: W3 replaces
it with the real analysis and keeps `tests/self_protect.rs` passing.

## For every item

- Port the matching tests too; `bench/compare.py` shows the pattern for checking against Python.
- Remove your rules from `rules::UNPORTED`.
- `cargo test && cargo clippy --all-targets` in `rust/`.
- Dependencies may be added to `Cargo.toml` (pure Rust only).

## Where the command reader stands (31 Dec: W1-W4, W6 without `production.rs`, parts of W5b)

Compared with 0.5.1 on Linux (30 and 31 Dec); not on Windows or macOS yet. `bench/answers/run.sh` says how to repeat it.

| Compared | Result |
|---|---|
| 3,076 answers and 2,845 analyses while the Python tests run | 7 answers differ, all where a test swaps part of the Python code for a fake (a Mac's disk, a git that fails), which the Rust program can't see |
| 127,501 altered commands (`fuzz.py`) | none differ |
| 7,402 answers about every kind of tool while the Python tests run | 8 differ, for the same reason |
| 27,621 made-up calls to file tools and connectors, and what the session remembers of them (`fuzz_tools.py`) | none differ |
| 3,602 parity cases | nothing `destructive_command` or `scope_violation` stops is let through, except folders a finished copy holds |
| 100,000-character commands | 1.8 s at most on Linux; a pattern that gives up asks |

Differences meant to be there:

- A delete inside the project is not questioned when the latest finished copy (`copies/saved.rs`) holds every file as
  it is now: `rm`, `git clean`, a folder with uncommitted changes, a data file. Not for the project folder itself,
  overwrites, deletes in git's history, or a `git clean` that could be pointed at another folder.
- A mistake inside the reader asks. 0.5.1 falls back to its text patterns alone.
- A pattern that takes too long asks. 0.5.1 keeps trying until the hook's time is up.
- RogueStop's own copies are protected (`rules/self_protect.rs`, and by name in `shell/tables.rs`).

- An overwrite is still questioned when a copy holds the old file, by a command or by Write, as in 0.5.1.

Ported: `destructive_command` and `scope_violation`, for commands, file tools and connectors, and the memory of what
the agent wrote itself (`overwrite::before` and `after`). Not started: `production_change`, which asks about the word
"prod" more than about the action, what a send carries (`send_rules`, `code_sends`, W5a), and unpacked archives in the
per-command undo (`_overwriting`, W8).
