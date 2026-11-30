#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
uv run python tools/extract_tools.py
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build
uv run python tools/ab_stubs.py
