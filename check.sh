#!/usr/bin/env bash
# Everything that must pass before a commit: formatting, lints, tests.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}"
low() { nice -n 15 ionice -c3 "$@"; }
low cargo fmt --all --check
low cargo clippy --workspace --all-targets --locked -- -D warnings
low cargo test --workspace --locked "$@"
