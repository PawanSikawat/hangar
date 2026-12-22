#!/bin/sh
# Workflow guards: every `uses:` is pinned to a full commit SHA (a tag can be
# moved), and no job that builds code holds `id-token` or `attestations`
# (#40 Z1-F05, Z1-F06). `actionlint` runs too when it is installed.
#
# Who may hold `id-token: write`:
#   - the signing jobs `attest` and `attest-installer` (they build nothing);
#   - the Pages job `deploy` in site.yml only, which must have no `run:` step, no
#     `actions/checkout` and no local `uses: ./` action, so it only publishes what an
#     earlier job built.
# No workflow may grant `id-token: write` (or write-all) for every job at the top level.
#
# WORKFLOW_DIR (default .github/workflows) lets scripts/workflow-check-test.sh point it
# at throwaway workflows.
set -u
cd "$(dirname "$0")/.." || exit 2
dir="${WORKFLOW_DIR:-.github/workflows}"
status=0
unpinned="$(grep -hE '^\s*-?\s*uses:' "$dir"/*.yml | grep -vE '@[0-9a-f]{40}( |$)' || true)"
if [ -n "$unpinned" ]; then
  echo "actions not pinned to a full commit SHA:" >&2
  echo "$unpinned" >&2
  status=1
fi
for f in "$dir"/*.yml; do
  awk -v f="$f" '
    function check() {
      if (job == "") return
      allowed = (job == "attest:" || job == "attest-installer:")
      pages = (job == "deploy:" && f ~ /(^|\/)site\.yml$/)
      if (sign && !allowed && !pages) { print f ": job " job " holds id-token/attestations but is not a signing job"; bad = 1 }
      if (sign && build) { print f ": signing job " job " also builds code"; bad = 1 }
      if (sign && pages && (hasrun || checkout || localuse)) { print f ": job " job " holds id-token but has a run step, a checkout or a local action"; bad = 1 }
    }
    /^[a-z-]+:/ { top = ($0 ~ /^permissions:/) }
    top && /^permissions: *write-all/ { print f ": top-level permissions is write-all"; bad = 1 }
    top && /^ +id-token: *write/ { print f ": top-level permissions grant id-token: write to every job"; bad = 1 }
    /^  [a-z0-9_-]+:$/ { check(); job = $1; build = 0; sign = 0; hasrun = 0; checkout = 0; localuse = 0; top = 0 }
    /(^|[^a-zA-Z0-9_.\/-])(cargo|npm|npx|pnpm|yarn|node|sh|bash|docker|make|pip|go) [a-z]/ { build = 1 }
    /^ +(- )?run:/ { hasrun = 1 }
    /uses: *actions\/checkout/ { checkout = 1 }
    /uses: *\.\// { localuse = 1 }
    /^ +(id-token|attestations): write/ { sign = 1 }
    END { check(); exit bad }
  ' "$f" >&2 || status=1
done
if command -v actionlint >/dev/null 2>&1; then
  actionlint "$dir"/*.yml || status=1
fi
exit "$status"
