# Drafts and approvals

How to review a draft, edit it, approve it or reject it, and what each of those does. It is for the person who decides what leaves their computer. It also explains the three policies (`approve`, `never`, `auto`) that decide whether a draft waits for you at all.

An automation never sends anything itself. When it wants to reply, comment or post, a run writes a **draft**: the full text, where it would go, and why. Hangar saves it and, depending on the policy for that action, holds it for you.

![A reply waiting in the Inbox with Send, Reject and Create draft buttons, flagged because the run tripped a prompt-injection check.](../assets/screens/inbox-draft-light.png)

## Review a draft

1. Open the **Inbox** and the **Waiting for me** tab. Click a draft. (Several similar drafts from one automation appear as one row: see [Decide a batch](#decide-a-batch).)
2. Read the header: the action ("Reply by hand", "Comment on a GitHub PR"), how it is carried out, and links to the run and the automation that proposed it.
3. Read the **Text**. This is exactly what will be sent.
4. Read where it goes. For a mail or message, the **Delivery** card lists who it is to. A **Contract** card lists the action's limits and whether the draft meets each. **Why** (the run's rationale) explains the proposal.
5. Check the banner, if there is one. Red means the draft comes from a case flagged for possible prompt injection: read every word and where it goes. See [Held runs](held-runs.md).

## Edit before you approve

Under **Text (edit before approving)** you can change the subject, the text and, when Hangar allows it, the target. What you approve is what is in those fields. Your edits stay while the page refreshes in the background (**Edited · kept while this page updates**). If the draft itself changed or was decided somewhere else while you edited, Hangar redraws it, keeps what you typed where it still applies, tells you, and decides nothing.

The target is fixed when the run named who the draft goes to or which message it replies to: editing it is refused, because it would be ignored. Reject the draft to send it somewhere else.

## Approve

The button depends on how the action is carried out:

| Action type | Button | What approving does |
|---|---|---|
| Manual (`type: manual`) | **Copy & approve** (`a`) | Copies the text to your clipboard and marks the draft **sent**. You send it yourself. |
| Through a connector (`type: agent`) | **Send** (`a`), and **Create draft in <service>** (`d`) when the action has a draft tool | Waits out an undo window, then Claude Code sends it through the connector with only the tools to find the thread and send. **Create draft** instead makes a draft in the service (a Gmail draft, say) for you to send from there. |
| A command (`type: command`) | **Send** (`a`) | Runs the action's command with the text, for example `gh pr comment` on the target. |
| A page (`type: page`) | A button that says what it will write | Creates, replaces or appends to a Notion page; the card shows the page as it is now and the change. |

For an action sent through a connector, **Send** starts the undo window (60 seconds unless the action sets `undo_secs`). While it runs the draft says "Sending in … s". **Undo** (`u`) puts it back in the Inbox unchanged; **Send now** (`n`) skips the wait. After the window the draft is `sent`. If the action names a `verify` tool, Hangar reads the sent message back and tells you if the service changed the text.

An approved draft goes out once, with exactly the text you approved. Every decision is in the [Audit log](daily-use.md#when-something-looks-wrong), with that text.

### If something stops it

- **Refused by the action's contract** or **Refused by Hangar**: the draft broke a rule and never waited for you. The next run proposes again. If the rule is wrong, change the contract in `actions.yaml`.
- **Its action is now set to Never**: the action's policy was changed after the draft was proposed, so approving is refused. The buttons are greyed with the reason; **Reject** still works.
- **The action failed**: the banner says why. If nothing was sent, **Back to Inbox** (`b`) puts the draft back to try again, and **I sent it myself** (`h`) records a reply you sent by hand. Otherwise a required action item is added.
- **This changed since you looked**: another browser decided it, or the text changed. Nothing was sent; reload and read it again.

## Reject

Press **Reject** (`r`). Hangar asks "Reject this draft?" and an optional reason. The automation is not told; the rejection is recorded, with your reason. Rejections and edits are what Hangar learns from: when it sees a pattern it proposes a rule, which you accept or reject in the Inbox ([Learning from your decisions](../definitions.md#learning-from-your-decisions)).

## Decide a batch

When several drafts of one action from one automation wait together, the Inbox shows one row ("4 Reply on the dev list drafts from `pr-review`"). Open it and every draft is listed whole. `j` and `k` move, `x` takes one out (it stays in the Inbox unchanged), `a` approves the rest and `r` rejects them. A batch is many single decisions: each draft goes through the same checks as when opened alone and is sent exactly as shown. One that changed since you read it, or must be decided alone, is skipped and listed with why. An action with `review_alone: true` is never batched.

## The three policies

Each automation names, per action, who decides. The policy lives in the automation's `permissions:` block:

```yaml
permissions:
  default: never          # anything not named below is refused
  note-to-self: auto      # carried out without waiting for you
  team-note: approve      # waits in the Inbox for you
  reply-by-hand: never    # not even offered to the agent
shadow: 3                 # optional: auto drafts wait for you until 3 runs were approved as written
```

| Policy | What happens to a draft |
|---|---|
| `approve` | It waits in your Inbox. This is the default when `permissions` leaves an action out. |
| `auto` | It is carried out as soon as the run's result is saved, with no one deciding. It waits for you instead while the automation is held, when its case is flagged, when the run went over its `limits:`, and while `shadow:` has not been satisfied. A breach of the action's contract refuses it. A change to an existing Notion page always waits for you. |
| `never` | The action is not even offered to the agent, and a draft for it is refused. |

Two things follow:

- **`default: never` and name what you use.** With `approve` or `auto` as the default, a run steered by text it read could fill your Inbox with drafts for actions the automation has no business with. The health check warns about this, and **Tighten…** on the automation's page lists what it could narrow ([Actions it may draft](../definitions.md#actions-it-may-draft)).
- **A contract limits the draft whatever the policy.** In `actions.yaml`:

```yaml
team-note:
  name: Team note
  description: A short note to the team, sent by you.
  type: manual
  contract:
    max_chars: 600
    links: [github.com]
```

A draft longer than 600 characters, or with a link to another host, is refused before it reaches you. The contract fields are in [actions.yaml](../definitions.md#actionsyaml).

Your own choices can change what waits. After ten unchanged approvals in a row of one action from one automation, the Inbox may offer **earned autopilot**; after five, **send unless you stop it** (30 minutes, with **Stop**). Both are offers: nothing changes until you accept, and a destructive action, one marked `never_auto: true`, a held automation or a flagged case is never offered. See [Earned autopilot](../definitions.md#earned-autopilot-send-on-their-own-what-you-always-approve-44) and [Send unless you stop it](../definitions.md#send-unless-you-stop-it-a-delayed-send-between-approving-and-autopilot-75).

## Approve without opening the app

On Telegram or Slack, **Approve from chat…** on the Alerts page sends each waiting draft to the chat with **Approve** and **Reject** buttons and a way back to Hangar (an **Open in Hangar** button on Slack, a link in the message on Telegram); on a Linux desktop, notifications can carry the same buttons, with **Open**. Each button works once, for 24 hours, for exactly the text shown. A draft from a held automation or a flagged case, one over its contract, or an action marked `never_remote: true` is never offered there: it waits in the Inbox. See [Approve where you are](../definitions.md#approve-where-you-are-43).

## Next steps

- [Held runs](held-runs.md): when a draft comes with a red banner.
- [Notifications](notifications.md): how you hear a draft is waiting.
- [Actions it may draft](../definitions.md#actions-it-may-draft) and [actions.yaml](../definitions.md#actionsyaml): the full fields.
- [Make your first automation](../start/first-automation.md).
