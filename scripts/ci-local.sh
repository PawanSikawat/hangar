#!/bin/sh
# Every job of .github/workflows/ci.yml, run here on the committed HEAD, for
# when GitHub Actions cannot run. Commit first, run this, push when it passes.
#
#   sh scripts/ci-local.sh [BASE]
#
# BASE is what changed-line coverage compares against (CI uses the push's
# previous commit): by default origin/main, so every unpushed commit counts.
# Every job runs even after one fails; the exit status is non-zero if any did.
# On macOS without rustup's llvm-tools, set LLVM_COV and LLVM_PROFDATA (for
# example to Homebrew's /opt/homebrew/opt/llvm/bin/llvm-cov and llvm-profdata).
# The jobs below are called through job(), which shellcheck cannot follow.
# shellcheck disable=SC2329
set -u

cd "$(dirname "$0")/.." || exit 2
base="${1:-origin/main}"
out="${TMPDIR:-/tmp}/hangar-ci-local"
mkdir -p "$out"
export CARGO_TERM_COLOR=always CARGO_PROFILE_DEV_DEBUG=line-tables-only

if [ -n "$(git status --porcelain)" ]; then
  echo "Uncommitted changes: CI checks a commit. Commit first, then run this." >&2
  exit 2
fi

results=""
failed=0
job() {
  name="$1"
  shift
  log="$out/$(echo "$name" | tr -c 'A-Za-z0-9\n' '-').log"
  printf '%s … ' "$name"
  if "$@" >"$log" 2>&1; then
    echo "success"
    results="$results
$name: success"
  else
    echo "FAILED (log: $log)"
    tail -20 "$log"
    results="$results
$name: FAILED"
    failed=1
  fi
}

rust() {
  cargo fmt --all --check &&
    cargo clippy --workspace --all-targets --locked -- -D warnings &&
    cargo test --workspace --locked
}

coverage() {
  CARGO_TARGET_DIR=target/cov cargo llvm-cov --workspace --locked --lcov --output-path "$out/lcov.info" &&
    node scripts/patch-coverage.mjs --base "$base" --lcov "$out/lcov.info" --min 95
}

install() {
  shellcheck install.sh scripts/install-test.sh scripts/ci-local.sh scripts/wait-for-ci.sh scripts/wait-for-ci-test.sh scripts/workflow-check.sh && sh scripts/install-test.sh && sh scripts/wait-for-ci-test.sh && sh scripts/workflow-check.sh
}

ui() {
  rm -rf "$out/walk"
  rm -rf "$out/smoke"
  cargo build --release --locked -p hangar &&
    target/release/hangar test --no-serve --dir "$out/smoke" &&
    node --test scripts/*.test.mjs &&
    node scripts/ui-walk.mjs --out "$out/walk" &&
    node scripts/scenarios.mjs
}

job "Format, lints, tests" rust
job "Changed-line coverage (95%)" coverage
job "Dependency advisories" cargo audit
job "Install script" install
job "UI walkthrough" ui

echo "
CI on $(git rev-parse --short HEAD) (coverage against $base):$results"
exit "$failed"
