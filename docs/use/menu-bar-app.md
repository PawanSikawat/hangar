# Menu bar app

The macOS menu bar app puts a count of what waits for you in the menu bar, opens the Inbox in one click, pauses and resumes everything, and lets you save a note from any app with a keyboard shortcut. It is for Mac users who run Hangar all day and want to see it without opening a browser tab. There is no Linux version.

The app only counts, captures and pauses. It shows no text from a draft or an item, takes no decision, writes no file and listens on nothing.

## Install it

Hangar builds the app on your Mac from sources inside the `hangar` program, signs it ad hoc (no developer account needed) and puts it in `~/Applications/Hangar.app`.

```sh
hangar app install
```

It needs macOS 13 or later and Apple's Command Line Tools. If they are missing, the command tells you to run `xcode-select --install`, then run it again. A folder of that name that is another app is never replaced.

Hangar never installs the app on its own. To update it after you upgrade Hangar, run `hangar app install` again (the installer, `install.sh`, does that for you when the app is already installed). To check:

```sh
hangar app status
```

```text
The menu bar app is not installed. Install it with `hangar app install`.
```

(That is the not-installed message; once installed, it prints the app's version and when it last talked to Hangar.) Settings → **Menu bar app** shows the same, with a warning while the app is older than Hangar.

## What the menu bar shows

- **A number** beside the icon: how many things wait in your Inbox. No number means nothing waits.
- **A red dot** after the number when something waiting is critical (a held automation, low disk, a draft about to miss its deadline).
- **A pause mark** on the icon when everything is paused.

Click the icon:

| Item | What it does |
|---|---|
| "3 waiting for you", "3 waiting, 1 critical" or "Nothing waiting" | The first line. Not clickable. |
| A note "You are away until …" | Shown while [Away](notifications.md#go-away-without-stopping-work-away) is on. |
| **Open Inbox (3)** | Opens the Inbox in your browser, signed in. |
| **Capture…** with its shortcut | Opens the capture box. |
| **Pause everything** / **Resume everything** | Pauses every schedule and event source, or resumes them. Manual runs still work. |
| **Start Hangar** | Shown when Hangar is not running. Starts it through your login shell, so your AI tools find your `PATH`; it logs to `state/serve.log`. |
| **Start Hangar at login** | A check mark: Hangar starts when you log in, if it is not running. macOS keeps this setting. |
| **Change hotkey…** | Opens Settings in the browser. |
| **Quit menu bar app** | Quits the app. Hangar keeps running. |

If Hangar is not running, the menu says "Hangar is not running". If the app cannot reach it, the menu says why in words (for example "Not connected: Claude Code failed its safety check for the menu bar app. Verify Claude Code again in AI tools.").

## Capture a note from anywhere

The default shortcut is **Control-Option-H**. It opens a small box over whatever app you are in.

1. Press the shortcut. The box asks "What do you want to remember or do?".
2. Type. The first line is the title; the rest is detail. At most 4,000 characters.
3. Press **Return** to save. **Shift+Return** starts a new line, **Esc** closes the box.

The text is saved as an action item. Hangar's triage (your default AI tool) then suggests its owner, priority and steps, as for an item captured with `c` in the app. If Hangar is not running, your text is kept and the box offers **Start Hangar and save**.

### Change or turn off the shortcut

In the app: **Settings → Menu bar app → Capture hotkey**, then **Save**. Hold `⌘`, `⌃` or `⌥`, then a letter, a digit, space or F1 to F20. Type `off` to turn it off. A value that is not a hotkey is refused with the reason. The app picks the change up within 15 seconds. If another app uses the shortcut, the menu says so and asks you to change it.

Or in `hangar.yaml`:

```yaml
capture_hotkey: ctrl+option+j     # cmd, ctrl, option and shift, then a to z, 0 to 9, space or f1 to f20; off turns it off
```

The key is the physical key in that position on a US (ANSI) keyboard, so on a Dvorak or AZERTY layout the letter shown is the key where it sits on a US one.

## What it can and cannot do

The app has a session of its own, listed as **Menu bar app** under Settings → Sessions, and it can call three routes and nothing else: read the counts, capture, and pause. **Sign out everywhere** ends the session and the app connects again by itself. Quitting the app never stops Hangar.

While an AI tool has failed one line of its safety check (the one that checks that a run cannot reach the app's way into Hangar), Hangar refuses the app until that tool verifies again and passes. The menu says which tool. If a tool can never pass it, `hangar app clear-gate <tool>` at your terminal opens the gate, and the audit log records that you did.

## Remove it

```sh
hangar app remove
```

It quits the app, deletes it and ends its session. Hangar itself keeps running, and nothing else changes.

## Next steps

- [A day with the app](daily-use.md).
- [Notifications](notifications.md): what the count and the red dot mean.
- [`capture_hotkey` and the menu bar app](../definitions.md#hangaryaml): the setting and the full description.
- [Uninstall](../operate/uninstall.md).
