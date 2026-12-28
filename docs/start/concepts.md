# How Hangar works

Every idea in Hangar in plain words, and how they fit together from "something happens" to "you approve and it is sent". Read this once if you have never used Hangar; the other pages assume these words.

## The short version

Hangar runs a job you described, on your own computer, with an AI tool such as Claude Code. The AI tool can do only what the job says it may. When the job wants something to leave your computer (a reply, a comment, a post), it does not send it. It writes a **draft**, and the draft waits for you.

```text
something happens          Hangar starts a run         the run reports            you decide
(a schedule, an event,  ─►  with an AI tool, inside  ─►  a summary, findings,  ─►  read the draft, edit it,
 or you press Run)          what the job may touch       action items, drafts       approve or reject
                                                                                      │
                                                                                      ▼
                                                                          exactly that text is sent
```

## The pieces

| Word | What it is |
|---|---|
| **Home** | The folder that holds everything: your definitions as plain files, and Hangar's records. By default `~/Hangar`. |
| **Automation** | One job, described in a file `automations/<id>/automation.yaml`: when it starts, what it does, what it may touch, what it may propose. |
| **Trigger** | What starts an automation: **manual** (you press Run), a **schedule** (a cron time such as weekdays at 09:00), or an **event** (a small program you name prints new things, such as new mails, one per line). |
| **Run** | One go at an automation. It has a status (queued, running, succeeded, failed, blocked, cancelled), a transcript, a cost and a result. |
| **Case** | A thread of work that lasts longer than one run, such as one pull request followed over several replies. Event automations open a case for the first matching event and follow up on the later ones. Automations whose every run stands alone say `lifecycle: single`. |
| **AI tool** (the **executor**) | The program that does the thinking in a run: Claude Code, Codex or Antigravity. Each automation uses one; you pick a default for the home. |
| **Capabilities** | What a run may touch: programs, folders (read or write), network hosts, secrets and connectors. Anything not listed is refused by the AI tool's own sandbox, not by a polite request in the prompt. |
| **Connector** | A service the run may use, such as GitHub or Gmail, at a named access level (`read`, `draft`, `write`, `destructive`). Connectors work on Claude Code. |
| **Skill** | Instructions for how to do one task, written in a `SKILL.md` file. The run can use it like a recipe. |
| **Guideline** | A soft rule put into the agent's prompt ("keep replies short"). It shapes style. It is not a limit: limits are capabilities and permissions. |
| **Knowledge pack** | A folder, git clone, web page or document set that Hangar indexes, so runs can look things up in it. |
| **Result** | What a run hands back: a summary, findings, action items and drafts. |
| **Finding** | Something the run noticed, with a severity (`info`, `issue` or `blocker`). Rules in the automation (`on_finding`) say what to do about each kind. |
| **Action item** | A to-do with an owner (you, the agent, another automation, or someone you wait on) and a priority (`required`, `recommended`, `optional`). They live on the **Action items** page. |
| **Alert** | A notification from Hangar to you: a draft waits, a run failed, an automation is held. Not the same as an action item. See [Notifications](../use/notifications.md). |
| **Action** | An outward thing a draft may do, defined once in `actions.yaml`: reply by mail, comment on a pull request, copy a note for you to send. |
| **Draft** | A run's proposal to use an action, with its full text. Nothing has happened yet. |
| **Policy** | Per action, per automation: `approve` (wait for you), `auto` (go out on its own) or `never` (refused). When left out, a draft waits for you. |
| **Contract** | Optional limits on an action that Hangar checks on every draft (allowed recipients, link hosts, length). A draft that breaks it is refused whatever the policy. |
| **Approval** | Your decision on a draft. Approving sends exactly the text on screen, including any edit you made. |
| **Hold** | When a run shows signs that text it read tried to steer it, Hangar stops the automation from acting on its own until you have looked. See [Held runs](../use/held-runs.md). |

## From "something happens" to "it is sent"

1. **Something happens.** A schedule comes due, an event source prints a new item that matches, or you press **Run**. Hangar checks that the automation may run: it is not paused or held, the budget has room, the disk has space, its health checks pass and its AI tool has passed **Verify safety** (see [Choose an AI tool](choose-ai-tool.md)).
2. **A run starts.** Hangar gives the AI tool a prompt (the steps, the inputs or the event, the case history, your guidelines, skills and knowledge) and a private workspace. It starts the tool confined to the automation's capabilities.
3. **The run reports.** It ends with a structured result: a summary, findings, action items and drafts. Hangar saves it with the full transcript.
4. **Hangar checks what the run did.** It reads the run's own tool calls, not what the agent said about itself. Signs of prompt injection hold the automation.
5. **Each draft is sorted.** Hangar checks it against the action's contract and the automation's policy for that action. A draft for an action set to `never` is refused. One set to `approve` goes to your **Inbox**. One set to `auto` goes on its own, unless the automation is held, the case is flagged, the run went over its limits, or the automation sets `shadow:` and has not yet had that many runs approved as written (shadow mode).
6. **You decide.** In the Inbox you read the draft, edit it if you like, and press approve or reject. See [Drafts and approvals](../use/drafts-and-approvals.md).
7. **It is sent, once.** Approving carries out the action with the text you approved. For an action that Hangar sends through a connector there is a short **undo window** (60 seconds unless the action says otherwise) in which Undo puts the draft back.
8. **It is recorded.** Every run, decision and change goes into the audit log, with the exact text.

Everything else Hangar does (learning from your edits, suggesting settings, retries) follows from this loop. It never skips the decision step unless you tell it to for a given action.

## What stays on your computer

- **Your definitions and records.** Automations, actions, skills, guidelines and knowledge are plain files in the home. Runs, drafts, items, the spend ledger and the audit log are in `state/hangar.db` and `runs/` next to them.
- **The app is local.** `hangar serve` listens on `127.0.0.1` only, and answers only a browser you signed in from the terminal.
- **Hangar sends no usage data.** The friction log (how much effort Hangar asks of you) is counts and times, kept on this machine, never text.
- **What your AI tool sends.** A run is a session of your AI tool, so what the run reads and writes goes to that tool's provider, as it does when you use the tool yourself. Hangar decides what the tool may read and touch; it does not sit between the tool and its provider.
- **What alerts send.** If you add a Slack, Teams, Telegram or webhook channel, it gets only Hangar's own words: the automation's id, what happened, counts and a link that works on your computer. Never a draft, a run title or the text of an event.

## Next steps

- [Make your first automation](first-automation.md): from one sentence, and by hand.
- [A day with the app](../use/daily-use.md): the screens and what needs you.
- [Frequently asked questions](faq.md): cost, privacy, what if the agent does something wrong.
- [Glossary](../reference/glossary.md): every term in one list.
