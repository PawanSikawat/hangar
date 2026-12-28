# Notifications

How Hangar tells you things, what interrupts you at once and what waits for a summary, and how to set quiet hours and a daily digest. It is for anyone who wants to hear about drafts and failures without being buzzed all day.

Everything Hangar tells you is one **alert**. Each has a kind (a draft waits, a run failed, an automation is held) and an urgency that Hangar decides when it raises the alert. You choose where alerts go and when they may interrupt.

## Where alerts go

Open **Alerts** (Govern). It holds the settings below and a **History** of what was sent, filterable by kind.

- **This computer** (**This Mac** on a Mac). On a Mac the card is **macOS notifications**; on Linux it is **Desktop notifications**, shown through the desktop's notification service. Without a desktop session (a server, over SSH, WSL) there are none, and Health's **Desktop notifications** row says so; send alerts to a chat instead. To turn them off, put `notifications: false` in `hangar.yaml`; alerts are still kept on the Alerts page and sent to channels.
- **Channels.** Slack (an incoming webhook), Microsoft Teams (a workflow), Telegram (a bot token and a chat id) and a **Webhook** (any `https` address that takes JSON, such as ntfy or Discord). Each card has **Set up…**, then **Test** to send a fixed message. Secrets are entered on the page and kept in `state/alerts.json`, which runs cannot read.

A channel gets only Hangar's own words: the automation's id, what happened, counts and a link back to the app that works on your computer. Never a run's title, a draft's text or an event. A webhook gets JSON with `kind`, `severity`, `automation`, `text`, `link` and `at`.

Per channel and for this computer, **Kinds and timing…** picks which kinds to send and whether they go **at once** or as **a daily summary** at a time you choose. A new channel gets every kind except `learning`.

## What interrupts you, and what waits

Hangar judges urgency once, the same for every channel. The Alerts page's **What interrupts you** card lists it:

| Urgency | What happens | Examples |
|---|---|---|
| **Critical** | Sent at once, even in quiet hours (unless you turned that off for the target). | An automation held after possible prompt injection, disk space, Hangar itself, a draft whose deadline falls within the hour. |
| **Normal** | Sent at once, but held in quiet hours and delivered as one message when they end. | A draft waits, a run failed or was blocked, a budget, an event source failing, an approved action that failed, evals failed, a deadline nearing. |
| **Low** | Only in the one digest, once you set its time. | A soft limit keeps being passed, a knowledge pack waits, suggestions and proposals. |

An alert also lapses when what it announced no longer waits: a draft decided meanwhile is dropped from a held message and never counted.

### Set the digest

On **What interrupts you**, set **One digest at** to a local time. Low alerts then wait for it, and every channel and this computer gets one message at that time: counts and a link, never a draft's text. A channel set to a daily summary uses the same time. With no time set, low alerts are routed like normal ones, so nothing waits for a digest that does not exist. It never goes inside quiet hours; it waits for them to end.

Nothing is sent on a day with nothing to say, and a day missed while Hangar was stopped goes at the next start.

### Set quiet hours

On **Quiet hours**, press **Edit…** beside **This computer** (**This Mac** on a Mac) or a channel, then set **Quiet from** and **Until** (for example 22:00 to 07:00) and the days a window starts on. Quiet hours are read on your clock, so a daylight-saving change neither loses a window nor repeats it.

- What would interrupt you inside the window is held and delivered as one message when it ends, with counts and a link, also if Hangar was stopped through the end (it goes at the next start).
- Critical alerts break through unless you turn that off for that target. The table shows **break through** or "held too (you turned this on)".

Hangar can also suggest quiet hours and a digest time from when you actually decide things, after enough days of use. The suggestion shows the exact line and writes nothing until you click Change; see [The digest time and quiet hours, from when you decide](../definitions.md#the-digest-time-and-quiet-hours-from-when-you-decide).

## Put one thing away: Snooze

On a draft, suggestion or problem in the Inbox, **Snooze…** (`z`) hides it until later today, tomorrow or a time you pick, then brings it back with a note. Snoozing only changes what you see and what notifies you; it never decides a draft or lifts a hold. A held automation is snoozed at most 4 hours at a time, and a draft is never snoozed past its deadline. A critical alert about a snoozed row is still sent, unless you tick **Also silence critical alerts about this row**.

## Go away without stopping work: Away

**Away…** on Today (or Settings → **Away**) takes a time you will be back. Until then Hangar keeps working and stops asking: schedules, events and drafts on autopilot go on, normal and low alerts are held on every channel and this computer, and critical alerts still break through unless you clear **Critical alerts still break through**. Nothing waiting is decided for you. A banner shows it with **Change…** and **Back now**. When you are back, Today says "Welcome back" and lists what happened, and each channel gets one message with counts.

## Decide from where the alert arrives

Telegram and Slack cards have **Approve from chat…**, and a Linux desktop card has **Approve from notifications**. A waiting draft then arrives with **Approve** and **Reject** buttons for exactly the text shown, and a way back to the draft in Hangar (an **Open** button on a Linux desktop, **Open in Hangar** on Slack, a link in the message on Telegram). They are off until you turn them on, and never offered for drafts from a held automation or a flagged case. See [Approve where you are](../definitions.md#approve-where-you-are-43).

## Limits to know

- At most 5 alerts of one kind go to a channel in an hour; the next one says how many were held back.
- A failed send is tried 3 times; a channel that keeps failing is reported once, on this computer.
- Alerts waiting when Hangar stopped are sent when it starts again.
- **Weekly recap** on the Alerts page is optional: pick a day, and Today gets a card comparing last week with the week before.

The full rules are in [Alerts](../definitions.md#alerts) and [Interrupt only when it is worth it](../definitions.md#interrupt-only-when-it-is-worth-it-50).

## Next steps

- [Drafts and approvals](drafts-and-approvals.md): what to do when "a draft waits" arrives.
- [Held runs](held-runs.md): the critical alert you should never miss.
- [Menu bar app](menu-bar-app.md): a count of what waits, always in view.
- [A day with the app](daily-use.md).
