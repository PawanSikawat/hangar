// Sample data shared by the mockups. One consistent world: four automations,
// their runs, the items and drafts those runs produced. Ages are what the list
// shows ("14m"); nothing here is real.

export const AUTOMATIONS = [
  { id: "release-vote", name: "Lumen release vote", trigger: "event", detail: "polls python3 bin/team-list-events.py every 15 min, matching title ~ /^\\[VOTE\\]/", executor: "claude", health: "pass", last: "14m", tags: ["lumen", "team", "release"] },
  { id: "lumen-discuss", name: "Lumen discussions", trigger: "event", detail: "polls python3 bin/team-list-events.py every 15 min, matching title ~ /^\\[DISCUSS\\]/", executor: "claude", health: "warn", last: "2h", tags: ["lumen"] },
  { id: "pr-digest", name: "Weekly PR digest", trigger: "schedule", detail: "cron 0 9 * * MON, missed ticks: latest", next: "in 6d 21h", executor: "claude", health: "fail", last: "3h", tags: ["github"] },
  { id: "example-script", name: "Example script", trigger: "manual", detail: "started by hand", executor: "command", health: "pass", last: "1d", tags: ["example"] },
];

// status, closure, title, automation, trigger, age
export const RUNS = [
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
  { id: "i11", priority: "optional", owner: "me", status: "dropped", title: "Report the flaky docs build upstream", age: "1w", tags: ["lumen"], auto: "release-vote" },
];

export const DRAFTS = [
  { id: "d1", status: "pending", action: "dev-list-reply", actionName: "Reply on the dev list", kind: "manual", subject: "Re: [DISCUSS] Deprecate the SubDAG compatibility layer", run: "r2", auto: "lumen-discuss", age: "2h" },
  { id: "d2", status: "pending", action: "github-comment", actionName: "Comment on a GitHub PR", kind: "command", subject: "Comment on example/lumen#4711", run: "r2", auto: "lumen-discuss", age: "2h" },
  { id: "d3", status: "sent", action: "dev-list-reply", actionName: "Reply on the dev list", kind: "manual", subject: "Re: [VOTE] Release Lumen Providers 2026-12-10", run: "r6", auto: "release-vote", age: "4d" },
  { id: "d4", status: "failed", action: "github-comment", actionName: "Comment on a GitHub PR", kind: "command", subject: "Comment on example/lumen#58102", run: "r6", auto: "release-vote", age: "4d" },
  { id: "d5", status: "rejected", action: "dev-list-reply", actionName: "Reply on the dev list", kind: "manual", subject: "Re: [VOTE] Release Lumen Providers 2026-12-03", run: "r8", auto: "release-vote", age: "1w" },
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
  { id: "lumen-dev-list", name: "Lumen dev list", trust: "medium", sources: 1, fresh: "3d", stale: true, used: ["lumen-discuss"], tags: ["lumen", "mail"], error: "fetch https://lists.example.org/… timed out after 30 s" },
];
