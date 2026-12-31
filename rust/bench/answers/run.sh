#!/bin/sh
# Compare the Rust shell check with 0.5.1. Needs `cargo build --release --examples` and the Python tests' packages.
#   sh rust/bench/answers/run.sh [work folder outside /tmp]     every question the Python tests ask
#   python rust/bench/answers/fuzz.py <seed> <seconds>          altered copies of those commands (after run.sh)
#   python rust/bench/answers/fuzz_tools.py <seed> <seconds>    made-up calls to file tools and connectors
# Nothing in a command is ever run.
cd "$(dirname "$0")/../../.." || exit 1
export ANSWERS="${1:-$HOME/rg-answers}" PYTHONPATH="src:rust/bench/answers"
export RUST_COMPARE="${RUST_COMPARE:-$PWD/rust/target/release/examples/compare}"
mkdir -p "$ANSWERS/tmp"; rm -f "$ANSWERS"/log.*
ls tests/test_*.py | grep -v "e2e\|frameworks\|api_proxy" | xargs -n1 -P4 sh -c \
  'python3 -m pytest -q -p answers_plugin --basetemp="$ANSWERS/tmp/$(basename "$0" .py)" "$0" 2>&1 | tail -1 | sed "s|^|$0 |"'
python3 rust/bench/answers/diff.py 30
