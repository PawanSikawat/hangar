#!/bin/sh
# The release gate's wait: CI must have passed on main for the tagged commit
# (#40 SHIP-F03). Used by .github/workflows/release.yml, tested by
# scripts/wait-for-ci-test.sh with a stand-in `gh`.
#
#   GITHUB_REPOSITORY=owner/repo GITHUB_SHA=<sha> sh scripts/wait-for-ci.sh
# WAIT_TRIES (default 80) and WAIT_SECONDS (default 30) bound the wait.
set -eu

tries="${WAIT_TRIES:-80}"
pause="${WAIT_SECONDS:-30}"
n=0
while [ "$n" -lt "$tries" ]; do
  n=$((n + 1))
  result="$(gh run list -R "$GITHUB_REPOSITORY" --workflow ci.yml --event push --branch main --commit "$GITHUB_SHA" --json status,conclusion \
    -q '[.[] | select(.status == "completed")][0].conclusion // ""')" || result=""
  case "$result" in
    success) echo "CI passed on main for $GITHUB_SHA"; exit 0 ;;
    # Not finished yet, or `gh` failed for a moment (an API error, a rate limit): ask again.
    "") sleep "$pause" ;;
    # A newer push to main cancels the run of the commit before it: that is
    # not a failure of the commit, but it is not a pass either (#40 Z1-F08).
    cancelled)
      echo "::error::CI on main for $GITHUB_SHA was cancelled (a newer push replaced it): re-run it (gh run rerun, or Re-run all jobs on that run), wait for it to pass, then push the tag again"
      exit 1 ;;
    *) echo "::error::CI on main for $GITHUB_SHA ended with $result; fix it before releasing"; exit 1 ;;
  esac
done
echo "::error::no finished CI run on main for $GITHUB_SHA (push the commit to main first)"
exit 1
