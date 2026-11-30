#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
PY=${PYTHON:-/Users/fer/.config/opencode/hexstrike-ai/.venv/bin/python}
export PATH="$HOME/.cargo/bin:$PATH"
"$PY" tools/extract_tools.py
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build
"$PY" tools/ab_stubs.py
