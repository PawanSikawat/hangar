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
    # A grant of id-token or attestations (or write-all, which includes them), in block or flow style.
    function grants(line) {
      return line ~ /^ +(id-token|attestations): *write/ || line ~ /permissions: *\{.*(id-token|attestations): *write/ || line ~ /^ +permissions: *write-all/
    }
    function check(   i, ok) {
      if (job == "") return
      allowed = (job == "attest:" || job == "attest-installer:")
      pages = (job == "deploy:" && f ~ /(^|\/)site\.yml$/)
      if (sign && !allowed && !pages) { print f ": job " job " holds id-token/attestations but is not a signing job"; bad = 1 }
      if (sign && build) { print f ": signing job " job " also builds code"; bad = 1 }
      if (sign && pages && (hasrun || checkout || localuse)) { print f ": job " job " holds id-token but has a run step, a checkout or a local action"; bad = 1 }
      if (sign && allowed) {
        # A signing job only copies the attestation bundle, each line matching one fixed form end to end (no chained command); any other command, action or local action is refused.
        for (i = 1; i <= nrun; i++) if (runl[i] !~ /^ *(\|[-+]?|>[-+]?|\[ -s "\$BUNDLE" \] \|\| \{ echo "::error::[A-Za-z0-9 ._-]*"; exit 1; \}|mkdir -p bundles|cp "\$BUNDLE" "?bundles\/([A-Za-z0-9._-]|\$\{\{ matrix\.[a-z]+ \}\})+"?)? *$/) { print f ": signing job " job " runs something other than the bundle copy: " runl[i]; bad = 1 }
        if (otheruse) { print f ": signing job " job " uses an action outside the signing allow-list"; bad = 1 }
        if (localuse) { print f ": signing job " job " uses a local action"; bad = 1 }
      }
    }
    /^[a-z-]+:/ { top = ($0 ~ /^permissions:/) }
    top && /^permissions: *write-all/ { print f ": top-level permissions is write-all"; bad = 1 }
    top && /^permissions: *\{.*(id-token|attestations): *write/ { print f ": top-level permissions grant id-token/attestations to every job"; bad = 1 }
    top && /^ +(id-token|attestations): *write/ { print f ": top-level permissions grant id-token/attestations to every job"; bad = 1 }
    /^  [a-z0-9_-]+:$/ { check(); job = $1; build = 0; sign = 0; hasrun = 0; checkout = 0; localuse = 0; otheruse = 0; nrun = 0; inrun = 0; top = 0 }
    # The lines of a run step: its one-line command, or the lines of its block scalar.
    inrun && match($0, /^ */) && (RLENGTH > runindent || $0 ~ /^ *$/) { runl[++nrun] = $0; next }
    { inrun = 0 }
    match($0, /^ *(- )?run:/) {
      hasrun = 1
      ind = $0; sub(/[^ ].*$/, "", ind); runindent = length(ind) + ($0 ~ /^ *- run:/ ? 2 : 0)
      rest = $0; sub(/^ *(- )?run: */, "", rest)
      runl[++nrun] = rest
      inrun = (rest ~ /^[|>][-+]?$/)
    }
    /(^|[^a-zA-Z0-9_.\/-])(cargo|rustup|rustc|npm|npx|pnpm|yarn|node|sh|bash|docker|make|pip|pip3|python|python3|go|gradle|mvn|java|ruby|perl|git|curl|wget) [a-z-]/ { build = 1 }
    /(^|[^a-zA-Z0-9_])\.\.?\/[A-Za-z0-9_.-]+ *( |$)/ && !/uses:/ { build = 1 }
    /uses: *actions\/checkout/ { checkout = 1 }
    /uses: *\.\// { localuse = 1 }
    /^ +(- )?uses: / && !/uses: *\.\// && !/uses: *actions\/(checkout|download-artifact|upload-artifact|attest-build-provenance|deploy-pages|upload-pages-artifact)@/ { otheruse = 1 }
    grants($0) { sign = 1 }
    END { check(); exit bad }
  ' "$f" >&2 || status=1
done
if command -v actionlint >/dev/null 2>&1; then
  actionlint "$dir"/*.yml || status=1
fi
exit "$status"
