#!/bin/sh
# Build a demo Hangar home: every kind of definition, a fake `claude` and an
# event file, so the UI can be exercised offline and the same way every time.
#
#   scripts/demo/make-home.sh <dir>
#   HANGAR_HOME=<dir> hangar serve
#
# Events: append JSON lines ({"id","case","title","url"}) to
# <dir>/events/<automation>.jsonl; the next poll picks them up.
set -eu
dir="${1:?usage: make-home.sh <dir>}"
here="$(cd "$(dirname "$0")" && pwd)"
[ -e "$dir" ] && { echo "$dir exists; pick a new folder" >&2; exit 1; }
mkdir -p "$dir"/bin "$dir"/events "$dir"/skills/rc-verification "$dir"/skills/summarize-thread "$dir"/guidelines \
  "$dir"/knowledge/lumen-repo/src "$dir"/knowledge/rc-history/notes "$dir"/knowledge/lumen-dev-list "$dir"/knowledge/design-notes \
  "$dir"/automations/release-vote/skills/provider-checks "$dir"/automations/release-vote/guidelines \
  "$dir"/automations/lumen-discuss/guidelines "$dir"/automations/pr-digest "$dir"/automations/example-script "$dir"/automations/release-notes
cd "$dir"
home="$(pwd)"
cp "$here/fake-claude.py" bin/claude && chmod +x bin/claude
touch events/release-vote.jsonl events/lumen-discuss.jsonl

cat > bin/events.py <<'EOF'
#!/usr/bin/env python3
"""Event source for the demo: prints events/<name>.jsonl from the home."""
import pathlib, sys
print(pathlib.Path(__file__).resolve().parent.parent.joinpath("events", f"{sys.argv[1]}.jsonl").read_text(), end="")
EOF

cat > hangar.yaml <<EOF
listen: 127.0.0.1:7879
max_concurrent_runs: 3
claude_binary: $home/bin/claude
triage_model: haiku
notifications: false
tick_secs: 2
EOF

cat > connectors.yaml <<'EOF'
github:
  name: GitHub
  description: Pull requests, issues and the API through the gh CLI.
  levels:
    read: ["Bash(gh pr view *)", "Bash(gh pr diff *)", "Bash(gh api repos/*)", "Bash(gh search prs *)"]
    write: ["Bash(gh pr comment *)", "Bash(gh pr review *)"]
  check: { name: gh is signed in, command: [sh, -c, "exit 0"], remedy: Run `gh auth login`. }
gmail:
  name: Gmail
  description: Your mailbox, through the claude.ai Gmail connector.
  levels:
    read: [mcp__claude_ai_Gmail__search_threads, mcp__claude_ai_Gmail__get_thread]
    draft: [mcp__claude_ai_Gmail__create_draft]
    write: [mcp__claude_ai_Gmail__send_message]
EOF

cat > actions.yaml <<'EOF'
dev-list-reply:
  name: Reply on the dev list
  description: You send it from your mail client; approving copies the text.
  type: manual
github-comment:
  name: Comment on a GitHub PR
  description: Posts the body as a PR comment with gh. (In this demo it always fails, to show a failed action.)
  type: command
  command: [sh, -c, "echo 'gh: HTTP 403: Resource not accessible by personal access token' >&2; exit 1", "{target}"]
reply-by-hand:
  name: Reply by hand
  description: Anything you carry out yourself.
  type: manual
EOF

cat > skills/rc-verification/SKILL.md <<'EOF'
---
name: rc-verification
description: Verify a release candidate - signatures, checksums, licences, a clean build and the smoke tests.
tags: [lumen, release]
---
# RC verification

Verify a release candidate before voting.

## 1. Fetch
```
svn co https://dist.example.org/repos/dist/dev/lumen/<version> rc
```

## 2. Signatures and checksums
- `gpg --verify` every `.asc` against the KEYS file
- `shasum -a 512 -c` every `.sha512`

## 3. Licences
Run RAT on the source tarball; any unapproved file is a blocker.
EOF
cat > skills/summarize-thread/SKILL.md <<'EOF'
---
name: summarize-thread
description: Summarize a mailing-list or GitHub thread - positions, open questions, who decides.
tags: [mail]
---
1. Read every message in order.
2. List each participant's position in one line.
3. End with the open questions.
EOF
cat > automations/release-vote/skills/provider-checks/SKILL.md <<'EOF'
---
name: provider-checks
description: Extra checks for provider releases - changelog entries and min-version bumps.
tags: [lumen, release]
---
- Every provider in the vote has a changelog entry for this version.
- Min-version bumps are called out in the vote email.
EOF
cat > guidelines/public-voice.md <<'EOF'
---
name: Public voice
description: How anything written in my name reads - plain, specific, no AI notes, no hedging.
tags: [writing]
---
- Lead with the point.
- Name the thing; avoid "this" without a noun.
- No sign-offs, no AI disclaimers.
EOF
cat > guidelines/lumen-naming.md <<'EOF'
---
name: Lumen naming
description: Use Lumen core's names for concepts; never invent new ones.
tags: [lumen, writing]
---
Use the names Lumen core uses (expand, partial, map, zip) in the language's casing.
EOF
cat > automations/release-vote/guidelines/vote-format.md <<'EOF'
---
name: Vote format
description: A vote reply states the vote, what was checked and on what, in that order.
tags: [release, writing]
---
1. **The vote** on its own line: `+1 (non-binding)`.
2. **What was checked**, as a short list.
3. **On what**: OS, architecture, Python version.

> Never explain a +1 at length. A -1 states the failing check and the exact output.
EOF
cat > automations/lumen-discuss/guidelines/briefing.md <<'EOF'
---
name: Briefing
description: A briefing leads with the decision being asked for, then the trade-offs.
tags: [writing]
---
Lead with the decision being asked for. Then the trade-offs, then what I should say, if anything.
EOF

echo "# Lumen source (demo)" > knowledge/lumen-repo/src/README.md
echo "# RC notes (demo)" > knowledge/rc-history/notes/KNOWN_ISSUES.md
cat > knowledge/lumen-repo/knowledge.yaml <<'EOF'
name: Lumen repository
description: The example/lumen checkout - code, docs and ADRs.
purpose: ground answers in the code
tags: [lumen, code]
sources:
  - { type: dir, path: src }
trust: high
refresh: "0 */6 * * *"
max_staleness_hours: 48
EOF
cat > knowledge/rc-history/knowledge.yaml <<'EOF'
name: RC verification history
description: Earlier RC checks, their scripts and the known issues.
purpose: what was decided before
tags: [release]
sources:
  - { type: dir, path: notes }
trust: high
EOF
cat > knowledge/lumen-dev-list/knowledge.yaml <<'EOF'
name: Lumen dev list
description: The public archive of dev@lumen.example.org.
purpose: past decisions and discussions
tags: [lumen, mail]
sources:
  - { type: url, url: "https://lists.example.org/list.html?dev@lumen.example.org" }
trust: medium
EOF
cat > knowledge/design-notes/knowledge.yaml <<'EOF'
name: Design notes
description: Notes that used to live in a folder that is gone.
purpose: shows a missing source
sources:
  - { type: dir, path: does-not-exist }
trust: low
EOF

cat > automations/release-vote/automation.yaml <<'EOF'
name: Lumen release vote
description: Tests each [VOTE] release candidate on dev@lumen.example.org, drafts my vote and follows the thread until its [RESULT].
tags: [lumen, team, release]
trigger:
  type: event
  source: { type: command, command: [python3, ../../bin/events.py, release-vote], interval_secs: 30 }
  match: { title: '^\[VOTE\]' }
  closes_case: { title: '\[RESULT\]' }
  first_poll: run
executor: { type: claude, effort: high, max_budget_usd: 25 }
steps:
  - { title: Read the thread, instructions: "Find the RC version, the artefact URL and the deadline in the [VOTE] message." }
  - { title: Verify the release, instructions: "Use the rc-verification skill: signatures, checksums, licences, a clean build, the smoke tests." }
  - { title: Check against history, instructions: Compare with the last three RCs in the rc-history knowledge pack. }
  - { title: Draft the vote, instructions: "Draft a reply in the vote-format guideline. +1 only if every required check passed." }
skills: [rc-verification, provider-checks]
knowledge: [lumen-repo, rc-history]
guidelines: [public-voice, vote-format]
capabilities:
  connectors: { github: read, gmail: read }
  tools: [gpg, git, python3, shasum, tar]
  network: [dist.example.org, downloads.example.org]
permissions: { default: approve, dev-list-reply: approve, github-comment: never }
on_finding:
  - { when: a required check fails, then: "draft a -1 for approval with the failing output, and a required item" }
  - { when: a licence or NOTICE gap, then: a recommended item for Claude to open a follow-up PR }
EOF
cat > automations/lumen-discuss/automation.yaml <<'EOF'
name: Lumen discussions
description: Writes a critical briefing for each [DISCUSS] thread, and drafts a reply when the topic is in my areas.
tags: [lumen]
trigger:
  type: event
  source: { type: command, command: [python3, ../../bin/events.py, lumen-discuss], interval_secs: 30 }
  match: { title: '^\[DISCUSS\]' }
  first_poll: run
executor: { type: claude, effort: medium, max_budget_usd: 6 }
steps:
  - { title: Read the thread and any linked PR }
  - { title: Brief me, instructions: Lead with the decision being asked for. }
skills: [summarize-thread]
knowledge: [lumen-repo, lumen-dev-list]
guidelines: [public-voice, lumen-naming, briefing]
capabilities:
  connectors: { github: read }
permissions: { default: approve }
EOF
cat > automations/pr-digest/automation.yaml <<'EOF'
name: Weekly PR digest
description: "Every Monday: my open PRs, reviews waiting on me, and what changed on the ones I follow."
tags: [github]
trigger: { type: schedule, cron: "0 9 * * MON" }
executor: { type: claude, effort: low, max_budget_usd: 2 }
skills: [summarize-thread]
capabilities:
  connectors: { github: read }
health:
  - name: GitHub login
    command: [sh, -c, "echo 'You are not logged into any GitHub hosts.'; exit 1"]
    remedy: gh auth login
EOF
cp "$here/../../crates/cli/starter/automations/example-script/automation.yaml" "$here/../../crates/cli/starter/automations/example-script/run.sh" automations/example-script/
cat > automations/release-notes/automation.yaml <<'EOF'
name: Release notes
description: Notes: drafted from merged PRs
trigger: { type: manual }
executor: { type: claude }
EOF
echo "demo home ready: $home (listens on 127.0.0.1:7879)"
