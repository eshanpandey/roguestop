# Does the Rust version answer like 0.5.1?

Cases are only judged, never run (except the fixed list in `undo.py`, inside a throwaway folder).

    pip install roguestop==0.5.1
    cargo build --release --manifest-path rust/Cargo.toml
    python parity/run.py --ref "roguestop hook claude-code" --cand "rust/target/release/roguestop hook claude-code" --out parity-report.txt

Differences are grouped by check, "0.5.1 stopped it and this one allows it" first. A program that
exits 70 counts as not ported. Without `--ref`, the answers recorded in `expected/` (Linux, as root)
are used; on another machine a few long paths are cut differently, so prefer `--ref`.

Useful options: `--only hard-` (part of a case id), `--cases parity/cases/hard.jsonl`,
`--mixed` (events alternate between the two, so they share state), `--upgrade` (0.5.1's "always allow"
still counts).

Undo, by what is restored on disk (Linux or macOS):

    python parity/undo.py --ref roguestop --cand rust/target/release/roguestop --mixed

Case files: `harvest.py` writes `tests.jsonl` from the test suite (see its docstring), `generate.py`
writes `public`, `sessions`, `paths` and `hard`. `incidents` and `documents` are kept as written.
The sandbox is `~/rg-parity-work`; its path must not contain "roguestop", which changes the answers.

Speed by check: `python parity/speed.py --ref roguestop --cand rust/target/release/roguestop`.

Real sessions: `python parity/sessions.py` (see its docstring). The session text is public data and is
not committed.
