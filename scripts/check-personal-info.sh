#!/usr/bin/env bash
# Blocks commits whose staged changes contain personal identifiers.
#
# The patterns live OUTSIDE the repo so they are never published:
#   ${HANGAR_PERSONAL_PATTERNS:-$HOME/.config/hangar/personal-patterns.txt}
# One fixed string per line (case-insensitive). Lines starting with # are ignored.
set -euo pipefail

patterns_file="${HANGAR_PERSONAL_PATTERNS:-$HOME/.config/hangar/personal-patterns.txt}"

if [[ ! -f "$patterns_file" ]]; then
  echo "personal-info: no patterns file at $patterns_file, skipping." >&2
  exit 0
fi

patterns="$(grep -v '^[[:space:]]*#' "$patterns_file" | grep -v '^[[:space:]]*$' || true)"
[[ -z "$patterns" ]] && exit 0

# Only inspect lines being added in this commit.
added="$(git diff --cached --no-color -U0 --diff-filter=ACMR | grep '^+' | grep -v '^+++' || true)"
[[ -z "$added" ]] && exit 0

hits="$(printf '%s\n' "$added" | grep -i -F -f <(printf '%s\n' "$patterns") || true)"
if [[ -n "$hits" ]]; then
  echo "personal-info: staged changes contain personal identifiers:" >&2
  printf '%s\n' "$hits" | head -20 >&2
  echo "Move these values to local config. They must not be committed." >&2
  exit 1
fi
