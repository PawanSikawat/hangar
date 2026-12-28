# Frequently asked questions

Plain answers to what newcomers ask first: what it costs, where your data goes, what happens when an agent gets something wrong, whether it can post without you, and how to stop it. Each answer says where it comes from, so you can check it.

## What does it cost?

Hangar itself is free: it is open source, under [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE), at your option. What costs money is the AI tool a run uses, through your own account with its provider.

- **Offline demo:** `hangar test` and the example script automation cost nothing; the demo's AI tools are built-in fakes.
- **Drafting a new automation from a sentence:** at most $0.10 on Claude Code. Codex and Antigravity report no cost, so a three-minute limit bounds them.
- **Verify safety:** one short run, about a cent, once per installed tool version.
- **A real run:** Claude Code reports dollars on the run page; Codex and Antigravity report tokens.

You set the ceiling yourself. `budget.monthly_usd` in `hangar.yaml` caps the whole home, and `budget.monthly_usd` in an automation's file caps that automation; over a cap, new runs are refused and you are told. `executor.max_budget_usd` stops one Claude Code run. Tokens are shown but never capped, because each tool counts them differently. The Overview's **Spend this month** card shows every AI-tool call Hangar made. Details: [Budgets and the spend ledger](../definitions.md#budgets-and-the-spend-ledger).

## Does my data leave my machine?

Hangar keeps its own records (definitions, runs, drafts, the audit log) in your home folder and uploads nothing. It has no usage reporting. The app listens on `127.0.0.1` only.

Three things do leave, and you control each:

- **Your AI tool talks to its provider.** A run is a session of Claude Code, Codex or Antigravity, so what it reads goes to that provider exactly as when you use the tool yourself. Hangar limits what the tool may read and touch ([capabilities](../definitions.md#automationyaml)); it does not stand between the tool and its provider.
- **Alert channels, if you add them.** Slack, Teams, Telegram and webhook alerts carry only Hangar's own words: the automation's id, what happened, counts and a link that works only on your computer. Never a draft, a run title or an event's text.
- **Approved actions.** When you approve a draft, its text goes where its action points: a mail through your Gmail connector, a comment through `gh`.

Hangar also reads outside sources you name, such as a repository, a web page or a document, when you add them as [knowledge](../definitions.md#knowledgeyaml). See [Security model](../operate/security-model.md).

## What if the agent does something wrong?

Several layers, from least to most effort:

- **It cannot do what its definition does not allow.** The AI tool's own sandbox enforces the programs, folders, hosts and connector levels the automation lists. A refused command shows on the run page with a one-click way to grant it if you agree.
- **It cannot act outward by itself.** Anything that leaves your computer is a draft you read first. A draft that breaks its action's contract is refused and never waits for you.
- **You can undo a send for a short while.** Actions sent through a connector wait in an undo window (60 seconds unless the action sets another) after you approve; **Undo** puts the draft back.
- **A bad run can be cancelled, retried or re-run.** **Cancel** stops a running run; **Retry** and **Re-run…** on its page start it again.
- **Signs of steering stop the automation.** If a run's own tool calls show it reached for Hangar's records or tried to act outward without a grant, the automation is held until you look. See [Held runs](../use/held-runs.md).
- **Everything is recorded.** The audit log keeps every run, decision and change, with the exact text.

If something already went out and the undo window is over, Hangar cannot take it back; that is why `approve` is the default for every action.

## Can it post or send without me?

Only if you set an action to `auto` for that automation. The default is `approve`: the draft waits for you. An action marked `never_auto: true` (the example `github-comment` action is) is never sent on its own, whatever the policy.

Hangar also offers, never on its own initiative:

- **Earned autopilot:** after you approve ten drafts of one action from one automation in a row, over a week, without changing a word, the Inbox offers to let such drafts send themselves, with a contract built from what they used and a 10-minute undo window. The first draft you reject or undo switches it back.
- **Send unless you stop it:** after five drafts you approved unchanged, the Inbox offers it. Once you accept, such a draft goes out 30 minutes after you opened it, unless you press **Stop**.

A held automation sends nothing on its own, and `auto` drafts wait in the Inbox instead. See [Drafts and approvals](../use/drafts-and-approvals.md).

## Does it run when my laptop sleeps?

No. Schedules and event sources run inside `hangar serve`, and Hangar does not keep your computer awake. While the computer sleeps or Hangar is stopped, nothing runs. When Hangar is running again, a schedule's `catch_up` setting decides what happens to the ticks it missed: `latest` (the default) runs once, `all` runs once per missed tick (at most ten), and `skip` waits for the next one. Event sources are polled again, and events wait at their source.

For a job that must run on time, keep Hangar running on a machine that stays on: [Keep Hangar running](../operate/always-on.md). On a Mac, the [menu bar app](../use/menu-bar-app.md) can start Hangar at login.

## Which operating systems does it run on?

| System | Status |
|---|---|
| macOS (Apple silicon and Intel) | Supported. The menu bar app and desktop notifications are macOS features. |
| Linux x86_64 | Supported, glibc 2.35 or newer (Ubuntu 22.04, Debian 12 and later; not Alpine). Desktop notifications work on a desktop session. |
| Linux ARM64 | Has a release build from v0.1.2 on; v0.1.0 and v0.1.1 have none. To build from source instead, see Install. |
| Windows | Only through WSL2, inside a Linux distribution. Not yet tried on a real Windows machine. |

See [Install](../getting-started.md#install) and [Windows (WSL2)](../getting-started.md#windows-wsl2).

## Can several people share a home?

Not as separate users. A home has one owner: there are no accounts or roles, and whoever opens the app from the terminal on that machine (a one-time link, good for 30 seconds) is the owner. A second `hangar serve` on the same home stops at once with "already running".

What you can share is the work:

- **One automation as one file.** `hangar export <automation>` writes a file with the automation and what it leans on, never a secret, run record, draft or profile value. `hangar import` brings it into another home paused, with every access it asks for needing its own tick. See [Share automations](../guides/sharing-automations.md).
- **The definitions in git.** The home is plain files, and `hangar init` writes a `.gitignore` that leaves out `state/`, `runs/`, `live/` and `exports/`.

## How do I stop everything?

From gentlest to firmest:

- **Pause all triggers.** **Settings → Switches → Pause every schedule and event source**, or **Pause every trigger** in the Go to… palette (`⌘K`, `Ctrl K` on Linux), or **Pause everything** in the menu bar app. Manual runs still work.
- **Cancel one run.** Open it and press **Cancel**.
- **Pause or disable one automation.** **Pause** on its page, or `enabled: false` in its file.
- **Stop Hangar.** Press `Ctrl+C` in the terminal where `hangar serve` runs. Running runs end as `cancelled`. A second `Ctrl+C` ends it at once.
- **Go quiet but keep working.** **Away…** on Today holds alerts until you are back; nothing is decided for you.

Held automations and spent budgets also stop runs by themselves.

## Next steps

- [How Hangar works](concepts.md).
- [Make your first automation](first-automation.md).
- [Drafts and approvals](../use/drafts-and-approvals.md).
- [Principles](../principles.md): the rules Hangar is built on.
