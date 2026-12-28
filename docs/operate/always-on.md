# Keep Hangar running

Schedules and event sources only fire while Hangar is running. This page shows how to start it, how to have it start when you log in on a Mac, and what happens to your schedules while the computer sleeps or Hangar is off. It is for anyone who wants morning automations to run without thinking about it.

## Start and stop Hangar

```sh
hangar serve --open
```

`hangar serve` runs the scheduler, the API and the web UI in the terminal where you start it. `--open` also opens the app in your browser, already signed in. The app listens on `127.0.0.1:7878` unless you change it (below).

To stop it, press Ctrl+C, or send `SIGTERM`. Runs that are going end as `cancelled`, not as crashes. Closing the terminal or dropping an SSH session (`SIGHUP`) stops it the same way, unless you started it with `nohup hangar serve &`, which asks for it to keep going.

Only one Hangar can serve a home at a time. A second `hangar serve` on the same home stops with:

```text
Error: another Hangar is already running on <home>; stop it first (its address is in state/serve.json)
```

If Hangar is already running and you want another browser or tab, use `hangar open`. See [Sign in a browser](#sign-in-a-browser) below.

## Start Hangar when you log in (macOS)

The [menu bar app](../use/menu-bar-app.md) can start Hangar for you:

1. Install it once: `hangar app install` (needs Apple's Command Line Tools: `xcode-select --install`).
2. Open its menu and tick **Start Hangar at login**. macOS keeps that setting, so it shows in System Settings under Login Items.
3. From then on, when you log in, the app starts. If Hangar is not running it starts Hangar through your login shell, so your AI tools are found on your `PATH`. Its output goes to `state/serve.log` in your home.

When Hangar is not running, the menu also offers **Start Hangar** for a one-off start. Quitting the app never stops Hangar, and the menu has no item that does: to stop a Hangar the app started, see [Stop Hangar](backup-and-restore.md#stop-hangar).

Before you remove the app with `hangar app remove`, turn **Start Hangar at login** off in its menu. macOS may keep listing the login item after the app is gone.

> **Note:** Hangar ships no launchd or systemd service of its own. On Linux, or on a Mac without the menu bar app, start `hangar serve` any way you start your other programs. Whatever starts it must give it your `PATH` (so it finds `claude`, `codex`, `agy` and `gh`) and, if your home is not `~/Hangar`, `HANGAR_HOME`.

## What happens while the computer sleeps

A sleeping computer runs nothing, and Hangar with it. When it wakes, the scheduler's next tick (every `tick_secs`, 15 seconds by default) sees which schedule times passed and applies each schedule's `catch_up` setting:

| `catch_up` | A schedule that missed ticks while Hangar was asleep or off |
|---|---|
| `latest` (the default) | Runs once, for all the ticks it missed. |
| `all` | Runs once for each missed tick, at most 10. |
| `skip` | Skips the missed ticks and waits for the next one. A tick that fell due in the last couple of minutes still runs. |

```yaml
trigger: { type: schedule, cron: "0 9 * * 1-5", catch_up: skip }
```

Choose `skip` for work that is only useful at its time, such as a briefing for the morning. Choose `latest` for work that is fine to run late, such as a weekly digest. The automation's page says in one line what it will do: see [Why it does (not) run](../definitions.md#why-it-does-not-run).

Two other cases follow the same rules:

- **Paused.** While everything is paused, or one automation is, nothing fires on its own. The ticks it misses are handled by its `catch_up` when you resume.
- **A schedule Hangar has never seen.** The first time it sees a schedule it only notes the starting point. It does not run for earlier times.

Event sources are different: an event waits at its source (your mailbox, a pull request) until Hangar polls again.

A run that was going when Hangar crashed or the computer lost power is marked failed at the next start, and `hangar serve` logs how many.

## Choose another address

The address comes from `listen` in `hangar.yaml`, or the `--listen` flag for one start:

```sh
hangar serve --listen 127.0.0.1:7900
```

Use another port when 7878 is taken, or to run a second home beside the first (one home per Hangar). Hangar does not accept a public address. The next section says why.

## Why it stays on loopback

`hangar serve` refuses any address that is not loopback:

```text
Error: Hangar only listens on a loopback address (got 0.0.0.0:7903)
```

The app can approve drafts and change definitions, so only programs on your computer should be able to reach it. Even on loopback it needs a session from `hangar open`, rejects other `Host` names, and requires a header a web page cannot send. [The security model](security-model.md) lists these.

## Sign in a browser

```sh
hangar open                   # opens a browser, signed in
hangar open --print           # prints the one-time link instead
hangar open --page inbox      # opens the Inbox (also: items, settings)
hangar open --rotate          # signs every browser out
```

The link works once, for 30 seconds. `--print` is for scripts, or for pasting into a browser Hangar could not open. A browser's session ends after 30 days unused; **Settings → Sessions** lists them, with **Sign out everywhere**. `hangar open` needs Hangar to be running; otherwise it stops with this message:

```text
Error: Hangar is not running: start it with `hangar serve`
```

## Run it on another computer you own

Hangar has no remote mode. Everything it does runs on the computer where `hangar serve` runs, and its app is reachable only from that computer. A second always-on machine can run its own Hangar: install it there, `hangar init`, start it with `hangar serve`, and sign in from that machine. To bring an automation from one home to another, use [`hangar export` and `hangar import`](../guides/sharing-automations.md); the import arrives paused. Homes are independent: a draft in one is not visible in the other.

## Next steps

- [Menu bar app](../use/menu-bar-app.md): the status item, capture shortcut and Start Hangar at login.
- [Triggers](../guides/triggers.md): schedules, `catch_up` and event sources.
- [Security model](security-model.md): why the app stays local.
- [Troubleshooting](troubleshooting.md): the port is in use, the browser is not signed in.
