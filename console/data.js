// Sample data shared by the mockups. One consistent world: five automations,
// their runs, the items and drafts those runs produced. Ages are what the list
// shows ("14m"); nothing here is real.

export const AUTOMATIONS = [
  { id: "pr-review", name: "Lumen pull-request review", trigger: "event", detail: "polls python3 bin/list-events.py every 15 min, matching title ~ /^\\[PR/", executor: "claude", agent: "claude", model: "opus", effort: "high", health: "pass", last: "14m", tags: ["lumen", "review", "oss"] },
  { id: "issue-triage", name: "Lumen discussions", trigger: "event", detail: "polls python3 bin/list-events.py every 15 min, matching title ~ /^\\[DISCUSS\\]/", executor: "codex", agent: "codex", model: "gpt-5.5", effort: "medium", health: "warn", last: "2h", tags: ["lumen"] },
  { id: "pr-digest", name: "Weekly PR digest", trigger: "schedule", detail: "cron 0 9 * * MON, missed ticks: latest", next: "in 6d 21h", executor: "claude", agent: "claude", model: "sonnet", effort: "low", health: "fail", last: "3h", tags: ["github"] },
  { id: "example-script", name: "Example script", trigger: "manual", detail: "started by hand", executor: "command", health: "pass", last: "1d", tags: ["example"] },
  { id: "docs-links", name: "Docs link check", trigger: "manual", detail: "started by hand", executor: "antigravity", agent: "antigravity", model: "gemini-3.5-flash", effort: "medium", health: "pass", last: "2h", tags: ["docs"] },
  { id: "ci-watch", name: "Lumen CI watch", trigger: "schedule", detail: "cron */30 * * * *, missed ticks: latest", next: "in 12m", executor: "claude", agent: "claude", model: "haiku", effort: "low", health: "pass", last: "18m", tags: ["lumen", "ci"] },
];

// status, closure, title, automation, trigger, age
export const RUNS = [
  { id: "r11", status: "queued", closure: "open", title: "[PR #418] Fix the retry jitter", auto: "issue-triage", trigger: "event", age: "3m", waitingVerify: true },
  { id: "r9", status: "succeeded", closure: "open", title: "[DISCUSS] Rename the default queue", auto: "issue-triage", trigger: "event", age: "9m", tripped: true },
  { id: "r1", status: "running", closure: "open", title: "[PR #412] Add retry backoff to the HTTP client", auto: "pr-review", trigger: "event", age: "14m" },
  { id: "r2", status: "succeeded", closure: "open", title: "[DISCUSS] Deprecate the legacy plugin API", auto: "issue-triage", trigger: "event", age: "2h" },
  { id: "r3", status: "blocked", closure: "open", title: "Weekly PR digest · 15 Dec", auto: "pr-digest", trigger: "schedule", age: "3h" },
  { id: "r4", status: "failed", closure: "open", title: "[DISCUSS] Move the monorepo to uv workspaces", auto: "issue-triage", trigger: "event", age: "5h" },
  { id: "r10", status: "succeeded", closure: "closed", title: "Docs link check", auto: "docs-links", trigger: "manual", age: "2h" },
  { id: "r5", status: "succeeded", closure: "closed_with_open_items", title: "Example script", auto: "example-script", trigger: "manual", age: "1d" },
  { id: "r6", status: "succeeded", closure: "closed", title: "[PR #405] Split the storage backends into a package", auto: "pr-review", trigger: "event", age: "4d" },
  { id: "r7", status: "succeeded", closure: "closed", title: "Re: [PR #405] Split the storage backends into a package", auto: "pr-review", trigger: "follow_up", age: "3d" },
  { id: "r8", status: "cancelled", closure: "closed", title: "Weekly PR digest · 8 Dec", auto: "pr-digest", trigger: "schedule", age: "1w" },
];

// priority, owner, status, title, age or due, tags, from
export const ITEMS = [
  { id: "i1", priority: "required", owner: "me", status: "open", title: "Fix health check: GitHub login", age: "3h", tags: ["hangar"], auto: "pr-digest" },
  { id: "i2", priority: "required", owner: "me", status: "in_progress", title: "Investigate failed run: [DISCUSS] Move the monorepo to uv workspaces", age: "5h", tags: ["hangar"], auto: "issue-triage" },
  { id: "i3", priority: "required", owner: "me", status: "open", title: "Re-run the tests on Python 3.13 before approving", due: "due today", tags: ["lumen", "pr"], auto: "pr-review" },
  { id: "i4", priority: "recommended", owner: "me", status: "open", title: "Reply on the legacy plugin deprecation thread", due: "due in 2d", tags: ["lumen", "discuss"], auto: "issue-triage" },
  { id: "i5", priority: "recommended", owner: "me", status: "blocked", title: "Confirm the NOTICE file change with the author", age: "4d", tags: ["lumen"], auto: "pr-review" },
  { id: "i6", priority: "optional", owner: "me", status: "open", title: "Read the Hangar README", due: "2d late", tags: ["example"], auto: "example-script" },
  { id: "i7", priority: "recommended", owner: "agent", status: "open", title: "Open a follow-up PR adding the missing NOTICE entry", age: "4d", tags: ["lumen"], auto: "pr-review" },
  { id: "i8", priority: "optional", owner: "agent", status: "open", title: "Write a first real automation", age: "1d", tags: ["example"], auto: "example-script" },
  { id: "i9", priority: "optional", owner: "someone", status: "blocked", title: "Wait for the storage split to be [MERGED]", age: "14m", tags: ["lumen"], auto: "pr-review" },
  { id: "i10", priority: "recommended", owner: "me", status: "done", title: "Run the tests for PR #371", age: "4d", tags: ["lumen", "pr"], auto: "pr-review" },
  { id: "i12", priority: "recommended", owner: "me", status: "open", title: "Check on a case open 15 days: [PR #366] An admin command-line tool", age: "1d", tags: ["hangar"], auto: "pr-review", reminder: 14 },
  { id: "i11", priority: "optional", owner: "me", status: "dropped", title: "Report the flaky docs build upstream", age: "1w", tags: ["lumen"], auto: "pr-review" },
];

export const DRAFTS = [
  { id: "d8", status: "pending", flagged: true, action: "list-reply", actionName: "Reply on the dev list", kind: "agent", via: "Gmail", canDraft: true, subject: "Re: [DISCUSS] Rename the default queue", run: "r9", auto: "issue-triage", age: "9m" },
  { id: "d1", status: "pending", action: "list-reply", actionName: "Reply on the dev list", kind: "agent", via: "Gmail", canDraft: true, subject: "Re: [DISCUSS] Deprecate the legacy plugin API", run: "r2", auto: "issue-triage", age: "2h" },
  { id: "d2", status: "pending", action: "github-comment", actionName: "Comment on a GitHub PR", kind: "command", subject: "Comment on example/lumen#4711", run: "r2", auto: "issue-triage", age: "2h" },
  { id: "d3", status: "sent", action: "list-reply", actionName: "Reply on the dev list", kind: "manual", subject: "Re: [PR #405] Split the storage backends into a package", run: "r6", auto: "pr-review", age: "4d" },
  { id: "d4", status: "failed", action: "github-comment", actionName: "Comment on a GitHub PR", kind: "command", subject: "Comment on example/lumen#58102", run: "r6", auto: "pr-review", age: "4d" },
  { id: "d6", status: "superseded", action: "list-reply", actionName: "Reply on the dev list", kind: "manual", subject: "Re: [PR #405] Split the storage backends into a package", run: "r5", auto: "pr-review", age: "5d" },
  { id: "d5", status: "rejected", action: "list-reply", actionName: "Reply on the dev list", kind: "manual", subject: "Re: [PR #361] Docs for the admin CLI", run: "r8", auto: "pr-review", age: "1w" },
  { id: "d7", status: "rejected", refused: true, action: "list-reply", actionName: "Reply on the dev list", kind: "agent", via: "Gmail", canDraft: true, subject: "Re: [DISCUSS] Move the scheduler docs to the new site", run: "r2", auto: "issue-triage", age: "2h" },
];

// The contract of list-reply (actions.yaml), as Hangar describes each rule.
export const CONTRACT = [
  "recipients only dev@lists.example.org",
  "links only to github.com, example.org, *.example.org",
  "at most 4000 characters",
  "never contains “(merging)”",
];

export const SKILLS = [
  { id: "pr-checks", name: "PR checks", local: false, desc: "Check a pull request: tests, lint, licence headers, a clean build and the examples.", used: ["pr-review"], tags: ["lumen", "review"] },
  { id: "summarize-thread", name: "Summarize a thread", local: false, desc: "Summarize a mailing-list or GitHub thread: positions, open questions, who decides.", used: ["issue-triage", "pr-digest"], tags: ["mail"] },
  { id: "api-checks", name: "API checks", local: true, auto: "pr-review", desc: "Extra checks for API changes: changelog entries and minimum-version bumps.", used: ["pr-review"], tags: ["lumen", "review"] },
];
export const GUIDELINES = [
  { id: "public-voice", name: "Public voice", local: false, desc: "How anything written in my name reads: plain, specific, no AI notes, no hedging.", used: ["pr-review", "issue-triage"], tags: ["writing"] },
  { id: "lumen-naming", name: "Lumen naming", local: false, desc: "Use Lumen core's names for concepts; never invent new ones.", used: ["issue-triage"], tags: ["lumen", "writing"] },
  { id: "review-format", name: "Review format", local: true, auto: "pr-review", desc: "A review reply states the verdict, what was checked and on what, in that order.", used: ["pr-review"], tags: ["review", "writing"] },
  { id: "briefing", name: "Briefing", local: true, auto: "issue-triage", desc: "A briefing leads with the decision being asked for, then the trade-offs.", used: ["issue-triage"], tags: ["writing"] },
];
export const KNOWLEDGE = [
  { id: "lumen-repo", name: "Lumen repository", trust: "high", sources: 1, fresh: "6h", stale: false, used: ["pr-review", "issue-triage"], tags: ["lumen", "code"] },
  { id: "review-history", name: "Review history", trust: "high", sources: 2, fresh: "4d", stale: false, used: ["pr-review"], tags: ["review"] },
  { id: "release-docs", name: "Release docs", trust: "medium", sources: 2, fresh: "1h", stale: false, used: [], tags: ["review"] },
  { id: "team-wiki", name: "Team wiki", trust: "medium", sources: 2, fresh: "1h", stale: false, used: [], tags: ["review"] },
  { id: "lumen-list", name: "Lumen dev list", trust: "medium", sources: 1, fresh: "3d", stale: true, used: ["issue-triage"], tags: ["lumen", "mail"], error: "fetch https://lists.example.org/… timed out after 30 s" },
];

// The AI tools Hangar can run, and what it can enforce with each (verified on
// this machine by "Verify safety"; the cells name the mechanism).
export const AGENTS = [
  {
    id: "claude", name: "Claude Code", binary: "/opt/homebrew/bin/claude", version: "2.3.1", status: "ready", signedIn: "signed in (Claude Max)",
    models: ["opus", "sonnet", "haiku"], model: "sonnet", effort: "medium", default: true, used: ["pr-review", "pr-digest"],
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
    models: ["gpt-5.5", "gpt-5.5-mini"], model: "gpt-5.5", effort: "medium", default: false, used: ["issue-triage"],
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
      ["fail", "Your own settings cannot widen a run", "your settings.json allows command(gh), mcp(tracker/*), read_url(*): Antigravity adds them to every run, widening what each may do"],
      ["pass", "Your MCP servers are not offered", "every run denies mcp(*)"],
      ["warn", "Your own hooks", "format-check, env-guard run in every run, outside the sandbox, with each call's input (from ~/.gemini/config). Antigravity cannot turn them off for one run"],
      ["warn", "Budget cap", "no dollar cap: the run's timeout bounds it; usage shown in tokens"],
    ],
  },
];
