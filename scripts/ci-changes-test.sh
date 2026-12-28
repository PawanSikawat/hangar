#!/bin/sh
# Tests for scripts/ci-changes.sh: a scratch repository and a stand-in `gh` that
# lists the commits whose CI passed (STUB_GREEN, newest first), so nothing touches
# the network.
#
#   sh scripts/ci-changes-test.sh
set -eu

here="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failures=0
# shellcheck disable=SC2016 # the stand-in's own variables, expanded when it runs
# It answers only the exact question the script must ask (passed push runs of CI on main),
# so a script that drops one of those filters gets no base and the tests below fail.
printf '#!/bin/sh\nif [ -n "${STUB_FAIL:-}" ]; then echo "HTTP 502" >&2; exit 1; fi\ncase " $* " in *" --workflow ci.yml "*"--event push "*"--branch main "*"--status success "*) ;; *) exit 0 ;; esac\nfor s in $STUB_GREEN; do echo "$s"; done\n' > "$work/gh"
chmod +x "$work/gh"

repo="$work/repo"
git init -q "$repo"
cd "$repo"
git config user.email ci@example.org
git config user.name ci
n=0
commit() { # commit <file> [file...]
  n=$((n + 1))
  for f in "$@"; do mkdir -p "$(dirname "$f")"; echo "$n $f" >> "$f"; done
  git add -A && git commit -qm "change $*" && git rev-parse HEAD
}

# run <event> [PR base]: the script's output for HEAD
run() {
  PATH="$work:$PATH" GITHUB_EVENT_NAME="$1" PR_BASE_SHA="${2:-}" GITHUB_REPOSITORY=example/lumen GITHUB_SHA="$(git rev-parse HEAD)" \
    STUB_GREEN="${green:-}" STUB_FAIL="${fail:-}" sh "$here/scripts/ci-changes.sh"
}

# check <name> <expected code> <expected site> <expected install> [event] [PR base]
# With `want_base` set, the base the script compared with must be that commit (or empty).
check() {
  out="$(run "${5:-push}" "${6:-}")"
  want="code=$2 site=$3 install=$4"
  got="$(printf '%s\n' "$out" | grep -v '^base=' | tr '\n' ' ' | sed 's/ $//')"
  if [ "${want_base+set}" = set ]; then
    want="$want base=$want_base"
    got="$got $(printf '%s\n' "$out" | grep '^base=')"
  fi
  if [ "$got" = "$want" ]; then
    echo "ok   $1"
  else
    echo "FAIL $1: want $want, got $got"
    failures=$((failures + 1))
  fi
}

first="$(commit crates/core/src/lib.rs)"
green="$first"
commit docs/roadmap.md > /dev/null
check "docs alone skip the code but build the docs site" false true false
commit README.md AGENTS.md .agents/rules/security.md .github/ISSUE_TEMPLATE/bug_report.yml > /dev/null
check "the README, AGENTS.md, .agents and issue templates are docs (the earlier docs change still builds the docs site)" false true false
commit crates/engine/src/lib.rs > /dev/null
commit docs/architecture.md > /dev/null
check "a code change whose run never passed is tested by the docs push after it" true true false
green="$(git rev-parse HEAD) $first"
commit docs/definitions.md > /dev/null
check "definitions.md is compiled into the binary, so it is code and a docs page" true true false
green="$(git rev-parse HEAD) $green"
commit docs/site/src/styles/theme.css > /dev/null
check "the docs site alone runs the docs site" false true false
green="$(git rev-parse HEAD) $green"
commit docs/guides/triggers.md > /dev/null
check "a page in a docs subfolder builds the docs site" false true false
green="$(git rev-parse HEAD) $green"
commit crates/core/src/lib.rs > /dev/null
check "a code change that only edits a file does not run the docs site" true false false
green="$(git rev-parse HEAD) $green"
git rm -q crates/engine/src/lib.rs
git commit -qm "delete a file"
check "a code change that deletes a file runs the docs check" true true false
green="$(git rev-parse HEAD) $green"
mkdir -p crates/core/src && git mv crates/core/src/lib.rs crates/core/src/lib2.rs
git commit -qm "rename a file"
check "a code change that renames a file runs the docs check" true true false
green="$(git rev-parse HEAD) $green"
commit install.sh > /dev/null
check "install.sh alone runs the install checks" false false true
green="$(git rev-parse HEAD) $green"
commit .github/workflows/ci.yml > /dev/null
check "a change to CI runs everything" true true true
green="$(git rev-parse HEAD) $green"
commit skills/example/SKILL.md > /dev/null
check "a path not known to be docs is code" true false false
green="$(git rev-parse HEAD) $green"
commit docs/using-the-app.md > /dev/null
fail=1
check "gh failing runs everything" true true true
fail=""
green="0000000000000000000000000000000000000000"
check "no passed run to compare with runs everything" true true true

# The base is the newest passed commit this one contains, never HEAD itself or one off its history.
green="$(git rev-parse HEAD)"
commit docs/roadmap.md > /dev/null
want_base="$green"
check "the newest passed ancestor is the base" false true false
side_base="$(git rev-parse HEAD)"
git checkout -q -b side
side="$(commit docs/side.md)"
git checkout -q -
commit docs/roadmap.md > /dev/null
green="$side"
want_base=""
check "a passed commit off this history is never the base" true true true
green="$(git rev-parse HEAD) $side_base"
want_base="$side_base"
check "a passed run of this very commit is never its own base" false true false
unset want_base

# A pull request compares with where it left its base branch.
git checkout -q -b feature
base="$(git rev-parse HEAD)"
commit docs/roadmap.md > /dev/null
check "a pull request of docs alone skips the code" false true false pull_request "$base"
commit crates/core/src/lib.rs > /dev/null
check "a pull request with code runs it" true true false pull_request "$base"
check "a pull request with no base runs everything" true true true pull_request ""

[ "$failures" = 0 ]
