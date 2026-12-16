#!/usr/bin/env sh
set -eu

run_step() {
    echo "==> $*"
    "$@"
}

run_step cargo fmt --all -- --check
run_step cargo clippy --all-targets -- -D warnings
run_step cargo clippy --no-default-features --all-targets -- -D warnings
run_step cargo test --workspace
run_step cargo test --no-default-features --workspace

echo "All local pre-flight checks passed."
