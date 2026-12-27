#!/usr/bin/env bash
# Tests for scripts/check-personal-info.sh: a scratch repository and patterns file, one
# staged change per case, which the hook must accept or refuse.
#
#   bash scripts/check-personal-info-test.sh
set -euo pipefail

here="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failures=0
printf '%s\n' '# patterns' 'sample-secret-name' 'someone@example.invalid' > "$work/patterns.txt"

# case <name> <ok|fail> <author name> <author email> <file to stage> <its text>
case_() {
  rm -rf "$work/r"
  git init -q "$work/r"
  (
    cd "$work/r"
    export GIT_AUTHOR_NAME="$3" GIT_AUTHOR_EMAIL="$4" GIT_COMMITTER_NAME="$3" GIT_COMMITTER_EMAIL="$4"
    mkdir -p "$(dirname "$5")"
    printf '%s\n' "$6" > "$5"
    git add -A
    HANGAR_PERSONAL_PATTERNS="$work/patterns.txt" bash "$here/scripts/check-personal-info.sh" >/dev/null 2>&1
  ) && got=ok || got=fail
  if [ "$got" = "$2" ]; then echo "ok   $1"; else echo "FAIL $1: expected $2, got $got"; failures=$((failures + 1)); fi
}

case_ "a neutral change by a neutral author passes" ok "Sam Example" "sam@users.noreply.example" a.txt "hello"
case_ "an added line with a pattern is refused" fail "Sam Example" "sam@users.noreply.example" a.txt "see Sample-Secret-Name here"
case_ "a staged path with a pattern is refused" fail "Sam Example" "sam@users.noreply.example" "fixtures/sample-secret-name.txt" "hello"
case_ "an author name with a pattern is refused" fail "Sample-Secret-Name" "sam@users.noreply.example" a.txt "hello"
case_ "an author email with a pattern is refused" fail "Sam Example" "someone@example.invalid" a.txt "hello"

# No patterns file: nothing to check against, so the hook skips.
rm -rf "$work/r"
git init -q "$work/r"
if (cd "$work/r" && printf 'x\n' > a.txt && git add -A && HANGAR_PERSONAL_PATTERNS="$work/none.txt" bash "$here/scripts/check-personal-info.sh" >/dev/null 2>&1); then
  echo "ok   no patterns file skips"
else
  echo "FAIL no patterns file skips"; failures=$((failures + 1))
fi

[ "$failures" = 0 ] || { echo "$failures failed"; exit 1; }
echo "all passed"
