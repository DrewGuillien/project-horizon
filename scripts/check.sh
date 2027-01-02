#!/usr/bin/env sh
set -eu

FAST=0
for arg in "$@"; do
    case "$arg" in
        --fast)
            FAST=1
            ;;
        *)
            echo "Unknown argument: $arg (supported: --fast)" >&2
            exit 2
            ;;
    esac
done

run_step() {
    echo "==> $*"
    step_start=$(date +%s)
    "$@"
    step_end=$(date +%s)
    echo "    ($((step_end - step_start))s)"
}

total_start=$(date +%s)

run_step cargo fmt --all -- --check
run_step cargo clippy --all-targets -- -D warnings
run_step cargo clippy --no-default-features --all-targets -- -D warnings
run_step cargo test --lib --bins --tests
if [ "$FAST" -eq 0 ]; then
    run_step cargo test --no-default-features --lib --bins --tests
else
    echo "==> skipping --no-default-features tests (--fast mode)"
fi

total_end=$(date +%s)
if [ "$FAST" -eq 0 ]; then
    echo "All local pre-flight checks passed in $((total_end - total_start))s."
else
    echo "Fast local checks passed in $((total_end - total_start))s."
fi
