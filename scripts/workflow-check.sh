#!/bin/sh
# Workflow guards: every `uses:` is pinned to a full commit SHA (a tag can be
# moved), and no job that builds code holds `id-token` or `attestations`
# (#40 Z1-F05, Z1-F06). `actionlint` runs too when it is installed.
set -u
cd "$(dirname "$0")/.." || exit 2
status=0
unpinned="$(grep -hE '^\s*-?\s*uses:' .github/workflows/*.yml | grep -vE '@[0-9a-f]{40}( |$)' || true)"
if [ -n "$unpinned" ]; then
  echo "actions not pinned to a full commit SHA:" >&2
  echo "$unpinned" >&2
  status=1
fi
# Only the two signing jobs and the Pages deploy job (site.yml, which builds nothing) may hold the token; a
# job that compiles (any build step, a dependency's build script) never holds
# `id-token` or `attestations` (#40 Z1-F05).
for f in .github/workflows/*.yml; do
  awk -v f="$f" '
    function check() {
      if (job == "") return
      if (sign && job != "attest:" && job != "attest-installer:" && job != "deploy:") { print f ": job " job " holds id-token/attestations but is not a signing job"; bad = 1 }
      if (sign && build) { print f ": signing job " job " also builds code"; bad = 1 }
    }
    /^  [a-z0-9_-]+:$/ { check(); job = $1; build = 0; sign = 0 }
    /(cargo|npm|make|pip|go) [a-z]/ { build = 1 }
    /^ +(id-token|attestations): write/ { sign = 1 }
    END { check(); exit bad }
  ' "$f" >&2 || status=1
done
if command -v actionlint >/dev/null 2>&1; then
  actionlint .github/workflows/*.yml || status=1
fi
exit "$status"
