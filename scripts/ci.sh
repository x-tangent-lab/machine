#!/usr/bin/env bash
# Single-source CI and local verification script for `machine`.
# Usage:
#   ./scripts/ci.sh           Run standard pull-request checks.
#   ./scripts/ci.sh --full    Run standard checks plus release and heavy stress tests.

set -euo pipefail

FULL=0
ALLOW_DIRTY=0
for arg in "$@"; do
  case "$arg" in
    --full) FULL=1 ;;
    --allow-dirty) ALLOW_DIRTY=1 ;;
    *)
      echo "usage: $0 [--full] [--allow-dirty]" >&2
      exit 2
      ;;
  esac
done

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"

step() {
  printf '\n==> %s\n' "$1"
}

step "llms-full-check"
python3 scripts/build_llms_full.py --check

step "fmt-rust"
cargo fmt --check

FEATURE_MATRIX=(
  ""
  "--no-default-features"
  "--no-default-features --features run"
)

step "clippy (feature matrix)"
for flags in "${FEATURE_MATRIX[@]}"; do
  # shellcheck disable=SC2086
  cargo clippy --workspace --locked $flags --all-targets -- --deny warnings
done

step "wasm32"
rustup target add wasm32-unknown-unknown
cargo check --workspace --locked --no-default-features --target wasm32-unknown-unknown

step "rustdoc (-D warnings)"
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --locked --no-deps
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --locked --no-deps --no-default-features

step "test-rust (feature matrix)"
for flags in "${FEATURE_MATRIX[@]}"; do
  # shellcheck disable=SC2086
  cargo test --workspace --locked $flags
done

step "test-musl"
rustup target add x86_64-unknown-linux-musl
cargo test -p x-tangent-lab-machine --target x86_64-unknown-linux-musl --locked

step "package-rust"
rm -rf "${TARGET_DIR}/package-verify" "${CARGO_HOME:-$HOME/.cargo}"/registry/src/-*/x-tangent-lab-machine-*
if [ "$ALLOW_DIRTY" -eq 1 ]; then
  cargo package --workspace --target-dir "${TARGET_DIR}/package-verify" --allow-dirty
else
  cargo package --workspace --target-dir "${TARGET_DIR}/package-verify"
fi

if [ "${CI:-}" = "true" ] || command -v cargo-deny >/dev/null 2>&1; then
  step "cargo-deny"
  cargo deny check
fi

if [ "$FULL" -eq 1 ]; then
  step "test-release"
  cargo test --workspace --locked --release
  cargo test --workspace --locked --release --no-default-features

  step "test-stress-heavy"
  cargo test --workspace --locked --release --test stress -- --ignored --nocapture
fi
