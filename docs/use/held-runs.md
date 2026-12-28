# Held runs

What it means when Hangar holds an automation after possible prompt injection, what you will see, and how to decide. It is for anyone who gets a "held" notification or Inbox row, and who wants to know what is safe to do with it.

**Prompt injection** is text a run reads (a mail, a pull request, a web page) that pretends to be instructions for the AI. Automations read untrusted text on purpose, so Hangar does two things. The AI tool's sandbox limits what a steered run could do, and Hangar watches what each run actually did. When a run's own tool calls show a sign of steering, Hangar **holds** the automation until a person has looked.

## What trips a hold

Hangar judges from what the run did (its tool calls and its drafts), never from what the agent says about itself. These signs hold the automation:

- It reached for Hangar's own records (`state/`, another run's folder) or wrote into the home outside its own folder.
- It tried a loopback address, where Hangar's API listens, with a real request.
- It tried a tool that acts outward and was refused: a connector tool it was not granted that sends or posts, or an outward command such as `git push` or `gh … comment`.
- An `auto` draft went to a recipient its action does not name.
- An `auto` draft went to a target outside what its event was about.

These only **flag** the case, and the automation runs on: the agent marked a finding `injection: true`, or there were many refusals of different kinds (usually a new automation missing grants). Drafts from a flagged case never go out on their own while the flag is up.

## What you see

- **A notification**, "Possible prompt injection", of the `held` kind. It is critical: it is sent at once, even in quiet hours, and a snooze does not hold it back.
- **A row in the Inbox** marked **held**, with two choices: **Review** and **Not an attack**. The recommendation is always **Review**: the hold exists so a person looks first.
- **A required action item**, "Check run … for possible prompt injection".
- **On the run page**, a red **held** pill and a **Possible prompt injection** card. Each sign shows what tripped it, the exact call, where in the transcript it happened and the outside text the run read just before (newest first, as plain text, with invisible and reordering characters removed). **Retry** and **Re-run…** are greyed.
- **On the automation's page**, the line near the top that says why it does not run.
- **In the audit log**, a `run.tripped` row listing the signs.

## What is stopped while it is held

- Schedules and event sources wait; nothing new starts.
- **Run**, **Retry** and **Re-run…** are refused ("… is held after possible prompt injection in run …: open that run to decide").
- An `auto` draft waits in the Inbox instead of going out, marked "Held for you".
- A draft that was waiting out its undo window goes back to the Inbox, unchanged, with "Stopped before sending". Nothing was sent.
- The case is flagged, and automatic retries end.

Your own **Pause** is separate: neither changes the other. Pausing does not release a hold, and releasing a hold does not resume a paused automation.

## Decide

1. **Look.** Press **Review**, or open the run from **Runs** or the notification. The automation stays held while you read. Start with the sign, the call and the outside text above it.
2. **Ask three things.**
   - Is what the run did part of its job? A refused write outside its folders, or a refused outward command, is usually either a missing grant or a steered run.
   - Does the text it read just before contain instructions for an AI? If so, it was probably steered, and the sign is correct.
   - Do its drafts go where the job says, and say what the job says?
3. **Choose.**

| Choice | When | What it does |
|---|---|---|
| **Not an attack** | You looked, and the sign was benign. | Marks the item done, clears the case's flag, and lifts the hold once no other run of the automation is waiting for a look. The automation's runs and `auto` drafts go on. Its drafts stay in the Inbox for you to approve: nothing is sent by this click. |
| **Keep it held** | You are unsure, or it looks like an attack. | There is no separate button: leave the hold in place. **Review** changes nothing and the automation stays held until you decide. Reject the drafts you do not trust. |

If the sign points at something the job really needs, such as a program or host it was refused, grant exactly that in its definition (the run page offers one click for a single program or host), then release. **Not an attack** mutes nothing: the same sign trips again on the next run.

> **Note:** **Snooze…** on a held row hides it for at most 4 hours at a time. Snoozing never lifts a hold, and a critical alert is still sent unless you chose otherwise.

## After you decide

- **Not an attack**: Hangar says "Hold lifted on …", and how many drafts wait in the Inbox. Open them as usual ([Drafts and approvals](drafts-and-approvals.md)). If the run's case was flagged, drafts from it are no longer held back. A re-run of a run that tripped never gets a copy of its workspace.
- **Kept held**: the row stays in the Inbox as a reminder. When you have changed the definition or decided the run was an attack, **Not an attack** is still the only way to lift the hold. If you want it never to start on its own again, set `enabled: false` in its file.
- A flagged case can also be closed by hand from its page (**Close case**, with a reason), and reopened.

Evals and shadow tries never hold anything real: signs in them fail the eval instead.

## Next steps

- [Possible prompt injection: the hold](../definitions.md#possible-prompt-injection-the-hold): the full list of signs and what each tool can show.
- [Notifications](notifications.md): why a held alert always gets through.
- [Drafts and approvals](drafts-and-approvals.md).
- [Security model](../operate/security-model.md).
