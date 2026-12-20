#!/bin/sh
# Tests for scripts/wait-for-ci.sh (the release gate): a stand-in `gh` answers
# with the conclusion in STUB_RESULT, so nothing touches the network.
#
#   sh scripts/wait-for-ci-test.sh
set -eu

here="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failures=0
# With STUB_FAIL_ONCE naming a file that does not exist yet, the first call fails (an API error).
# shellcheck disable=SC2016 # the stand-in's own variables, expanded when it runs
printf '#!/bin/sh\nif [ -n "${STUB_FAIL_ONCE:-}" ] && [ ! -e "$STUB_FAIL_ONCE" ]; then : > "$STUB_FAIL_ONCE"; echo "HTTP 502" >&2; exit 1; fi\nprintf "%%s" "$STUB_RESULT"\n' > "$work/gh"
chmod +x "$work/gh"

# check <name> <conclusion> <expected exit> <expected text>
check() {
  out="$(PATH="$work:$PATH" STUB_RESULT="$2" STUB_FAIL_ONCE="${fail_once:-}" GITHUB_REPOSITORY=example/lumen GITHUB_SHA=abc123 WAIT_TRIES=2 WAIT_SECONDS=0 \
    sh "$here/scripts/wait-for-ci.sh" 2>&1)" && code=0 || code=$?
  if [ "$code" = "$3" ] && printf '%s' "$out" | grep -q "$4"; then
    echo "ok   $1"
  else
    echo "FAIL $1: exit $code, output: $out"
    failures=$((failures + 1))
  fi
}

check "a passed run releases" success 0 "CI passed on main"
check "a cancelled run says to re-run it" cancelled 1 "was cancelled.*re-run it"
check "a failed run is named" failure 1 "ended with failure"
check "no finished run fails after the wait" "" 1 "no finished CI run"
fail_once="$work/failed-once"
check "a gh call that fails once is asked again" success 0 "CI passed on main"

[ "$failures" = 0 ]
