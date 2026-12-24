#!/bin/sh
# Copy the build's design system into the mockups, so both share markup and CSS.
# usage: ./sync.sh [path to a hangar checkout on main]   (default: ../../hangar)
set -eu
src="${1:-$(dirname "$0")/../../hangar}/crates/server/ui"
[ -f "$src/components.js" ] || { echo "no Hangar UI at $src" >&2; exit 1; }
for f in desktop.js styles.css views.css components.js md.js question.js today.js away.js countdown.js recap.js favicon.svg; do cp "$src/$f" "$(dirname "$0")/$f"; done
echo "synced from $src"
