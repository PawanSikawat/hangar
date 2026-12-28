# Control what an automation may send, post or run

An automation never sends, posts or changes anything outside your computer by itself. It proposes a **draft**, and one of your **actions** carries it out after you approve it. This page shows how to define actions in `actions.yaml`, how each automation's `permissions` say which ones it may draft, and what you approve. It is for anyone who wants an automation to reply, comment or notify, and to keep that safe.

> **Note:** Read-only work needs no action. Reading a pull request, a thread or a folder is a capability ([Capabilities](capabilities.md)); an action is for anything that leaves.

## How a draft becomes an outward call

1. A run proposes a draft: the action's id, a target (where it goes), an optional subject, the body, and why.
2. Hangar checks it against the automation's `permissions` and the action's `contract`. A draft that fails is refused and never reaches you.
3. By default, the draft waits in the **Inbox**. You read exactly what would be sent, edit it, **Reject** it or approve it.
4. Approving carries out the action: Hangar sends the approved text, not what the agent writes later.

Which action does what is the **kind** of action:

| `type` | What approving does | Use it for |
|---|---|---|
| `manual` | copies the text and marks it sent; you carry it out yourself | anything you want to do yourself: a note, a chat message |
| `command` | runs a program you wrote in `actions.yaml`, with the text on its standard input | `gh pr comment`, a script, `mail` |
| `agent` | Claude Code sends it with one connector tool you name | mail, Slack: anything with a connector |
| `page` | writes a Notion or Confluence page through your connector | see [the reference](../definitions.md#pages-in-notion-or-confluence-type-page-90) |

## Define the actions an automation can draft

Start with two: a comment on a pull request (a command) and a summary mailed to yourself (an agent action through a connector).

```yaml
# actions.yaml
note-to-self:
  name: Note to self
  description: A note you keep; approving it marks it done.
  type: manual

pr-comment:
  name: Comment on a pull request in example/app
  description: Posts the approved text as a comment on a pull request in example/app.
  type: command
  command: [gh, pr, comment, "{target}", --body-file, "-"]
  stdin: body
  timeout_secs: 120
  never_auto: true
  contract:
    targets: ["https://github.com/example/app/pull/*"]
    links: [github.com]
    max_chars: 3000
    only_for: [pr-follow]

mail-me:
  name: Mail me a summary
  description: A short summary mailed to my own address through Gmail; Send waits so you can undo.
  type: agent
  connector: gmail
  send: mcp__claude_ai_Gmail__send_message
  draft: mcp__claude_ai_Gmail__create_draft
  instructions: "Write a new message to {{profile.email}} with the approved subject and body."
  undo_secs: 30
  contract:
    to: ["{{profile.email}}"]
    links: []
    max_chars: 2000
```

This file passes `hangar check` (with the `gmail` connector from the starter `connectors.yaml` and an `email` value in your [profile](profile.md)). The full field list is in the [actions reference](../definitions.md#actionsyaml).

**A command action.** `command` is a program and its arguments: no shell. Placeholders `{target}`, `{subject}`, `{run_id}` and `{draft_id}` each become exactly one argument. The body travels on standard input with `stdin: body` (or `subject` or `target`). Writing `{body}` in the command is refused when the file loads, because a command line can be read by other programs while it runs. A failed command becomes a required action item with the approved text attached.

**An agent action.** Claude Code delivers it with the one connector tool you name in `send` and/or `draft` (and at most the `find` tools to locate a thread). With `send`, **Send** waits `undo_secs` (default 60, at most 3600; `0` sends at once) so you can **Undo**. With `draft`, **Create draft** puts it in the outbox without sending. The automation's own runs never get the `send` or `draft` tool: only the delivery you approved does.

**A contract.** Rules Hangar checks, not the agent: who the text may go to (`to`), where (`targets`), which links, how long, words that must or must not appear, and which automations may propose it (`only_for`). A draft that breaks one is refused whatever the policy, so even an `auto` action can only send what the contract allows. The contract is checked when the run proposes, when you send (your edits too), just before the action runs, and, for an agent action, on the outward call itself. See [Contracts](../definitions.md#contracts).

**Where it goes.** A message to an address is pinned by that address. One to a place with no address (a Slack channel, an issue) is pinned by `destination:` or `contract.targets`. An agent action with nothing pinning where it goes is refused before anything runs. See [Destinations](../definitions.md#destinations).

## Give each automation only the actions it needs

`permissions` in `automation.yaml` is a policy per action:

```yaml
permissions:
  default: never
  pr-comment: approve
  mail-me: approve
```

| Policy | Meaning |
|---|---|
| `approve` | the draft waits in the Inbox until you decide (the default when `permissions` leaves an action out) |
| `auto` | Hangar carries it out without asking, once the contract allows it |
| `never` | the action is not even offered to the agent; a draft for it is refused and counted on the automation's page |

**Write `default: never` and name each action the automation uses.** With `default: approve` or `auto`, a run can draft for any action in `actions.yaml`, including ones that have nothing to do with this automation. A run steered by what it read could fill your Inbox with them, or, under `auto`, carry one out. `hangar check` warns about it:

```text
! Drafts only for its own actions: default approve: it may also draft github-comment, mail-me, note-to-self, pr-comment and reply-by-hand, which its permissions never name
    fix: Tighten… on the automation, or set permissions.default: never and name the actions it uses
```

**Tighten…** on the automation's page narrows this for you, on your click. It lists each action `permissions` does not name; the ones its runs drafted in the last 90 days, or that its steps name in code form (`like-this`, not in plain prose), are ticked and keep a policy, and the rest are no longer offered. It shows the exact change before applying it. A name in `permissions` that is not in `actions.yaml` is a definition problem. See [Actions it may draft](../definitions.md#actions-it-may-draft).

Keep `auto` for low-risk, reversible actions with a tight contract, and begin with `shadow: 5` on the automation: `auto` drafts then wait for you until the drafts of 5 runs were approved as written. An `auto` action that sends to whatever target a run drafts, with no `contract.targets`, draws its own warning ("Auto actions pin their target"). On an `action`, `never_auto: true` means Hangar never offers it as an autopilot, and `review_alone: true` means every draft is opened and decided on its own, never in a batch.

## What you approve, and what can never be proposed

You approve the exact text. In the Inbox a draft shows the text, where it goes and the contract ticked against it, with **Reject**, an edit button and an approve button: **Copy & approve** for a manual action, **Send** for a command or an agent action, and **Create draft in** the outbox (Gmail, for example) where the action has a `draft` tool. The [drafts guide](../use/drafts-and-approvals.md) covers the daily routine.

A draft is never proposed, offered or carried out when:

- the action's policy for that automation is `never`, or the action is not in `actions.yaml`;
- it breaks the action's contract;
- its text holds characters you cannot see (zero-width, reordering and the like), or its target is longer than 300 characters or hides part of itself;
- it is over a run's limits (at most 20 drafts and 200 action items per run; the extras are dropped and a required item says so);
- it is for a held automation or a flagged case and would go out on its own: those wait for you.

A run that tries a tool that sends something outward and was refused, or that drafts to a place its action does not name, **holds** the automation until you look at it. See [Held runs](../use/held-runs.md).

> **Note:** Hangar-run read tools (`run_by: hangar`) only read, and only commands known to read. A command that writes (`comment`, `merge`, `push`, `create`) is refused there on purpose: anything that leaves goes through an action and a draft.

## Next steps

- [Capabilities](capabilities.md): what a run may read, write and reach before it ever drafts.
- [Findings, action items and alerts](findings-and-items.md): how a run asks for your attention without drafting.
- [Drafts and approvals](../use/drafts-and-approvals.md): reviewing, editing and sending drafts day to day.
- [Reference: actions.yaml](../definitions.md#actionsyaml), [Contracts](../definitions.md#contracts).
