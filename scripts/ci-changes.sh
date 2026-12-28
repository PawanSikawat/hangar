#!/bin/sh
# Which CI jobs a push or pull request needs, so a change to the docs alone does not
# build and test the code. Used by .github/workflows/ci.yml, tested by
# scripts/ci-changes-test.sh with a stand-in `gh` and a scratch repository.
#
#   GITHUB_EVENT_NAME=push GITHUB_REPOSITORY=owner/repo GITHUB_SHA=<sha> sh scripts/ci-changes.sh
#   GITHUB_EVENT_NAME=pull_request PR_BASE_SHA=<sha> sh scripts/ci-changes.sh
#
# Prints `code=`, `site=` and `install=` (true or false) and `base=` (the commit
# compared with, or empty), one per line, for $GITHUB_OUTPUT.
#
# A push is compared with the newest commit on main whose CI passed, never only with
# the commit before it: when a newer push cancels the run of a code change, the docs
# push after it must still test that code, or the release gate would see a green run
# for untested code. Anything this script cannot tell, and any path it does not know
# to be documentation, runs everything.
set -eu
# File names are split on white space below; never expand them as patterns.
set -f

code=false site=false install=false base=""
all() { code=true site=true install=true; }

if [ "${GITHUB_EVENT_NAME:-push}" = pull_request ]; then
  base="$(git merge-base "${PR_BASE_SHA:-}" HEAD 2>/dev/null)" || base=""
else
  # Newest first. A `gh` failure (an API error, a rate limit) leaves no base: everything runs.
  shas="$(gh run list -R "${GITHUB_REPOSITORY:-}" --workflow ci.yml --event push --branch main --status success --limit 50 \
    --json headSha -q '.[].headSha' 2>/dev/null)" || shas=""
  for s in $shas; do
    if [ "$s" != "${GITHUB_SHA:-}" ] && git merge-base --is-ancestor "$s" HEAD 2>/dev/null; then
      base="$s"
      break
    fi
  done
fi

if [ -z "$base" ] || ! files="$(git diff --name-only "$base" HEAD 2>/dev/null)"; then
  base=""
  all
else
  # A file deleted or renamed can leave a repository link of the docs site dead: build and check it.
  if [ -n "$(git diff --name-only --diff-filter=DR "$base" HEAD 2>/dev/null)" ]; then site=true; fi
  for f in $files; do
    case "$f" in
      # Compiled into the binary (`hangar docs`): code, and a page of the docs site.
      docs/definitions.md) code=true site=true ;;
      # The docs site and everything it is built from.
      docs/site/* | docs/*.md | docs/assets/*) site=true ;;
      # Read by people only.
      docs/* | README.md | AGENTS.md | CONTRIBUTING.md | SECURITY.md | LICENSE-* | .agents/* | \
        .github/ISSUE_TEMPLATE/* | .github/pull_request_template.md) ;;
      install.sh | scripts/*.sh) install=true ;;
      # A change to CI itself runs all of it.
      .github/workflows/*) all ;;
      *) code=true ;;
    esac
  done
fi

printf 'code=%s\nsite=%s\ninstall=%s\nbase=%s\n' "$code" "$site" "$install" "$base"
