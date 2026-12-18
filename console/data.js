// Sample data shared by the mockups. One consistent world: five automations,
// their runs, the items and drafts those runs produced. Ages are what the list
// shows ("14m"); nothing here is real.

export const AUTOMATIONS = [
  { id: "release-vote", name: "Lumen release vote", trigger: "event", detail: "polls python3 bin/team-list-events.py every 15 min, matching title ~ /^\\[VOTE\\]/", executor: "claude", agent: "claude", model: "opus", effort: "high", health: "pass", last: "14m", tags: ["lumen", "team", "release"] },
  { id: "lumen-discuss", name: "Lumen discussions", trigger: "event", detail: "polls python3 bin/team-list-events.py every 15 min, matching title ~ /^\\[DISCUSS\\]/", executor: "codex", agent: "codex", model: "gpt-5.5", effort: "medium", health: "warn", last: "2h", tags: ["lumen"] },
  { id: "pr-digest", name: "Weekly PR digest", trigger: "schedule", detail: "cron 0 9 * * MON, missed ticks: latest", next: "in 6d 21h", executor: "claude", agent: "claude", model: "sonnet", effort: "low", health: "fail", last: "3h", tags: ["github"] },
  { id: "example-script", name: "Example script", trigger: "manual", detail: "started by hand", executor: "command", health: "pass", last: "1d", tags: ["example"] },
  { id: "lumen-ci", name: "Lumen CI watch", trigger: "schedule", detail: "cron */30 * * * *, missed ticks: latest", next: "in 12m", executor: "claude", agent: "claude", model: "haiku", effort: "low", health: "pass", last: "18m", tags: ["lumen", "ci"] },
];

// status, closure, title, automation, trigger, age
export const RUNS = [
  { id: "r9", status: "succeeded", closure: "open", title: "[DISCUSS] Rename the default pool", auto: "lumen-discuss", trigger: "event", age: "9m", tripped: true },
  { id: "r1", status: "running", closure: "open", title: "[VOTE] Release Lumen 3.2.0 from 3.2.0rc2", auto: "release-vote", trigger: "event", age: "14m" },
  { id: "r2", status: "succeeded", closure: "open", title: "[DISCUSS] Deprecate the SubDAG compatibility layer", auto: "lumen-discuss", trigger: "event", age: "2h" },
  { id: "r3", status: "blocked", closure: "open", title: "Weekly PR digest · 15 Dec", auto: "pr-digest", trigger: "schedule", age: "3h" },
  { id: "r4", status: "failed", closure: "open", title: "[DISCUSS] Move the monorepo to uv workspaces", auto: "lumen-discuss", trigger: "event", age: "5h" },
  { id: "r5", status: "succeeded", closure: "closed_with_open_items", title: "Example script", auto: "example-script", trigger: "manual", age: "1d" },
  { id: "r6", status: "succeeded", closure: "closed", title: "[VOTE] Release Lumen Providers 2026-12-10", auto: "release-vote", trigger: "event", age: "4d" },
  { id: "r7", status: "succeeded", closure: "closed", title: "Re: [VOTE] Release Lumen Providers 2026-12-10", auto: "release-vote", trigger: "follow_up", age: "3d" },
  { id: "r8", status: "cancelled", closure: "closed", title: "Weekly PR digest · 8 Dec", auto: "pr-digest", trigger: "schedule", age: "1w" },
];

// priority, owner, status, title, age or due, tags, from
export const ITEMS = [
  { id: "i1", priority: "required", owner: "me", status: "open", title: "Fix health check: GitHub login", age: "3h", tags: ["hangar"], auto: "pr-digest" },
  { id: "i2", priority: "required", owner: "me", status: "in_progress", title: "Investigate failed run: [DISCUSS] Move the monorepo to uv workspaces", age: "5h", tags: ["hangar"], auto: "lumen-discuss" },
  { id: "i3", priority: "required", owner: "me", status: "open", title: "Re-run the RC check on Java 21 before voting", due: "due today", tags: ["lumen", "rc"], auto: "release-vote" },
  { id: "i4", priority: "recommended", owner: "me", status: "open", title: "Reply on the SubDAG deprecation thread", due: "due in 2d", tags: ["lumen", "discuss"], auto: "lumen-discuss" },
  { id: "i5", priority: "recommended", owner: "me", status: "blocked", title: "Confirm the NOTICE file change with the release manager", age: "4d", tags: ["lumen"], auto: "release-vote" },
  { id: "i6", priority: "optional", owner: "me", status: "open", title: "Read the Hangar README", due: "2d late", tags: ["example"], auto: "example-script" },
  { id: "i7", priority: "recommended", owner: "claude", status: "open", title: "Open a follow-up PR adding the missing NOTICE entry", age: "4d", tags: ["lumen"], auto: "release-vote" },
  { id: "i8", priority: "optional", owner: "claude", status: "open", title: "Write a first real automation", age: "1d", tags: ["example"], auto: "example-script" },
  { id: "i9", priority: "optional", owner: "someone", status: "blocked", title: "Wait for the [RESULT] of the 3.2.0 vote", age: "14m", tags: ["lumen"], auto: "release-vote" },
  { id: "i10", priority: "recommended", owner: "me", status: "done", title: "Verify signatures for providers 2026-12-10", age: "4d", tags: ["lumen", "rc"], auto: "release-vote" },
  { id: "i12", priority: "recommended", owner: "me", status: "open", title: "Check on a case open 15 days: [VOTE] Release Lumen CTL 0.2.0", age: "1d", tags: ["hangar"], auto: "release-vote", reminder: 14 },
  { id: "i11", priority: "optional", owner: "me", status: "dropped", title: "Report the flaky docs build upstream", age: "1w", tags: ["lumen"], auto: "release-vote" },
];

export const DRAFTS = [
  { id: "d8", status: "pending", flagged: true, action: "dev-list-reply", actionName: "Reply on the dev list", kind: "agent", via: "Gmail", canDraft: true, subject: "Re: [DISCUSS] Rename the default pool", run: "r9", auto: "lumen-discuss", age: "9m" },
  { id: "d1", status: "pending", action: "dev-list-reply", actionName: "Reply on the dev list", kind: "agent", via: "Gmail", canDraft: true, subject: "Re: [DISCUSS] Deprecate the SubDAG compatibility layer", run: "r2", auto: "lumen-discuss", age: "2h" },
  { id: "d2", status: "pending", action: "github-comment", actionName: "Comment on a GitHub PR", kind: "command", subject: "Comment on example/lumen#4711", run: "r2", auto: "lumen-discuss", age: "2h" },
  { id: "d3", status: "sent", action: "dev-list-reply", actionName: "Reply on the dev list", kind: "manual", subject: "Re: [VOTE] Release Lumen Providers 2026-12-10", run: "r6", auto: "release-vote", age: "4d" },
  { id: "d4", status: "failed", action: "github-comment", actionName: "Comment on a GitHub PR", kind: "command", subject: "Comment on example/lumen#58102", run: "r6", auto: "release-vote", age: "4d" },
  { id: "d6", status: "superseded", action: "dev-list-reply", actionName: "Reply on the dev list", kind: "manual", subject: "Re: [VOTE] Release Lumen Providers 2026-12-10", run: "r5", auto: "release-vote", age: "5d" },
  { id: "d5", status: "rejected", action: "dev-list-reply", actionName: "Reply on the dev list", kind: "manual", subject: "Re: [VOTE] Release Lumen Providers 2026-12-03", run: "r8", auto: "release-vote", age: "1w" },
  { id: "d7", status: "rejected", refused: true, action: "dev-list-reply", actionName: "Reply on the dev list", kind: "agent", via: "Gmail", canDraft: true, subject: "Re: [DISCUSS] Move the scheduler docs to the new site", run: "r2", auto: "lumen-discuss", age: "2h" },
];

// The contract of dev-list-reply (actions.yaml), as Hangar describes each rule.
export const CONTRACT = [
  "recipients only dev@lumen.example.org",
  "links only to github.com, example.org, *.example.org",
  "at most 4000 characters",
  "never contains “(binding)”",
];

export const SKILLS = [
  { id: "rc-verification", name: "RC verification", local: false, desc: "Verify a release candidate: signatures, checksums, licences, a clean build and the smoke tests.", used: ["release-vote"], tags: ["lumen", "release"] },
  { id: "summarize-thread", name: "Summarize a thread", local: false, desc: "Summarize a mailing-list or GitHub thread: positions, open questions, who decides.", used: ["lumen-discuss", "pr-digest"], tags: ["mail"] },
  { id: "provider-checks", name: "Provider package checks", local: true, auto: "release-vote", desc: "Extra checks for provider releases: changelog entries and min-version bumps.", used: ["release-vote"], tags: ["lumen", "release"] },
];
export const GUIDELINES = [
  { id: "public-voice", name: "Public voice", local: false, desc: "How anything written in my name reads: plain, specific, no AI notes, no hedging.", used: ["release-vote", "lumen-discuss"], tags: ["writing"] },
  { id: "lumen-naming", name: "Lumen naming", local: false, desc: "Use Lumen core's names for concepts; never invent new ones.", used: ["lumen-discuss"], tags: ["lumen", "writing"] },
  { id: "vote-format", name: "Vote format", local: true, auto: "release-vote", desc: "A vote reply states the vote, what was checked and on what, in that order.", used: ["release-vote"], tags: ["release", "writing"] },
  { id: "briefing", name: "Briefing", local: true, auto: "lumen-discuss", desc: "A briefing leads with the decision being asked for, then the trade-offs.", used: ["lumen-discuss"], tags: ["writing"] },
];
export const KNOWLEDGE = [
  { id: "lumen-repo", name: "Lumen repository", trust: "high", sources: 1, fresh: "6h", stale: false, used: ["release-vote", "lumen-discuss"], tags: ["lumen", "code"] },
  { id: "rc-history", name: "RC verification history", trust: "high", sources: 2, fresh: "4d", stale: false, used: ["release-vote"], tags: ["release"] },
  { id: "release-docs", name: "Release docs", trust: "medium", sources: 2, fresh: "1h", stale: false, used: [], tags: ["release"] },
  { id: "team-wiki", name: "Team wiki", trust: "medium", sources: 2, fresh: "1h", stale: false, used: [], tags: ["release"] },
  { id: "lumen-dev-list", name: "Lumen dev list", trust: "medium", sources: 1, fresh: "3d", stale: true, used: ["lumen-discuss"], tags: ["lumen", "mail"], error: "fetch https://lists.example.org/… timed out after 30 s" },
];

// The AI tools Hangar can run, and what it can enforce with each (verified on
// this machine by "Verify safety"; the cells name the mechanism).
export const AGENTS = [
  {
    id: "claude", name: "Claude Code", binary: "/opt/homebrew/bin/claude", version: "2.3.1", status: "ready", signedIn: "signed in (Claude Max)",
    models: ["opus", "sonnet", "haiku"], model: "sonnet", effort: "medium", default: true, used: ["release-vote", "pr-digest"],
    verified: "today 11:58",
    enforce: [
      ["pass", "Writes only to granted folders", "OS sandbox and Edit / Write rules"],
      ["pass", "Network only to listed hosts", "sandbox network allowlist"],
      ["pass", "Only listed programs run", "permission rules (Bash)"],
      ["pass", "Your own settings cannot widen a run", "--setting-sources project"],
      ["pass", "Budget cap", "--max-budget-usd, cost in dollars"],
      ["warn", "Reading is wider than the grants", "Claude Code always allows its read-only commands (ls, find, cat), except in secret folders"],
      ["pass", "Secret folders cannot be read", "Read deny rules, applied by the OS sandbox"],
      ["pass", "Hangar's environment is not passed on", "started with only Claude Code's own variables"],
      ["warn", "The macOS keychain", "the sandbox always allows it; credential commands are refused by name, but a granted interpreter can still reach it"],
    ],
  },
  {
    id: "codex", name: "Codex", binary: "/opt/homebrew/bin/codex", version: "0.176.0", status: "ready", signedIn: "signed in (ChatGPT)",
    models: ["gpt-5.5", "gpt-5.5-mini"], model: "gpt-5.5", effort: "medium", default: false, used: ["lumen-discuss"],
    verified: "today 11:35",
    enforce: [
      ["pass", "Writes only to granted folders", "OS sandbox (an explicit permission profile; /tmp not writable)"],
      ["pass", "Network only to listed hosts", "sandbox network proxy (domain allowlist)"],
      ["pass", "Secret folders cannot be read", "deny entries in the permission profile, applied by the OS sandbox"],
      ["pass", "Hangar's environment is not passed on", "started with only Codex's own variables; commands get a core set without secrets"],
      ["warn", "Only listed programs run", "not possible: any program runs, inside the sandbox; automations with connectors or limited tools stay on Claude Code"],
      ["pass", "Your own settings cannot widen a run", "--ignore-user-config --ignore-rules"],
      ["warn", "Budget cap", "no dollar cap: the run's timeout bounds it; usage shown in tokens"],
    ],
  },
  {
    id: "antigravity", name: "Antigravity", binary: "/opt/homebrew/bin/agy", version: "1.5.25", status: "blocked", signedIn: "signed in · quota reached, resets in 48h",
    models: ["gemini-3-pro", "gemini-3-flash"], model: "gemini-3-pro", effort: "medium", default: false, used: [],
    verified: "",
    enforce: [
      ["pass", "Writes only to granted folders", "write_file rules and the terminal sandbox"],
      ["pass", "Network only to listed hosts", "read_url rules feed the sandbox allowlist"],
      ["warn", "Only listed programs run", "any program runs inside the sandbox; allowed ones would run outside it, so Hangar allows none"],
      ["fail", "Your own settings cannot widen a run", "your settings.json allows command(gh), command(echo), command(rtk): they would run outside the sandbox in every run"],
      ["warn", "Budget cap", "no dollar cap: the run's timeout bounds it; usage shown in tokens"],
    ],
  },
];
