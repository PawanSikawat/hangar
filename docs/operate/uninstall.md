# Uninstall

This page shows how to remove Hangar completely: the program, the macOS menu bar app, the AI-tool skills that `hangar skills install` added, and your home folder with everything in it. It is for anyone who is done with Hangar, or who wants a clean start before installing again.

Hangar keeps what it makes in a few known places, and nothing is hidden elsewhere. The order below matters in two spots: stop Hangar first, and remove the menu bar app before you delete the home.

## Before you remove anything

Decide what you want to keep.

- **Your definitions.** If you want your automations later, put the home in git (see [What to keep in git](home-folder.md#what-to-keep-in-git)), or save one with `hangar export <id> --out ~/<id>.hangar.yaml` (one readable file, never a secret or a run record). Without `--out` the file goes to `exports/` in the home, which step 5 deletes. The `--out` file must not exist yet, and its folder must.
- **Your history.** Runs, drafts and decisions are in `state/` and `runs/` of the home. To keep them, make a backup first: [Backup and restore](backup-and-restore.md).
- **Chat channels.** If you connected Telegram or Slack for alerts or for approving from chat, the bot and its tokens belong to you at those services. Deleting the home deletes the copy Hangar kept (`state/alerts.json`); revoke the bot at Telegram or Slack if you will not use it.

## 1. Stop Hangar

Press Ctrl+C in the terminal where `hangar serve` runs. If the menu bar app started Hangar, quitting the app does not stop it: follow [Stop Hangar](backup-and-restore.md#stop-hangar), which uses the process id in `state/serve.json`. See also [Keep Hangar running](always-on.md#start-and-stop-hangar). Runs that are going end as `cancelled`.

Schedules and event triggers fire only while Hangar runs, so once it is stopped nothing happens on its own.

## 2. Remove the menu bar app (macOS)

If you installed the menu bar app:

1. Open its menu and turn off **Start Hangar at login**.
2. Remove the app:

   ```sh
   hangar app remove
   ```

   It quits the app, deletes `~/Applications/Hangar.app` and ends the app's session in your home. Use `--home` or `HANGAR_HOME` if your home is not `~/Hangar`. Do this before you delete the home, because it needs the home to end the session.
3. Check:

   ```sh
   hangar app status
   ```

   It prints `The menu bar app is not installed.` and a hint to install it.

macOS may keep listing Hangar under System Settings, Login Items after the app is gone. Remove the entry there if it stays.

If you never installed the app, `hangar app remove` says so and removes no app. It still ends the app's session in your home, if there is one.

## 3. Remove the AI-tool skills

`hangar skills install` copied five skills where your AI tools load them: `~/.claude/skills` (Claude Code) and `~/.agents/skills` (Codex and Antigravity). Each one is a folder. Remove them:

```sh
for dir in ~/.claude/skills ~/.agents/skills; do
  for skill in hangar-design hangar-automation hangar-skill hangar-guideline hangar-knowledge; do
    rm -rf "$dir/$skill"
  done
done
```

`hangar skills list` prints the skills your binary ships, in case a later version adds more. If you ran `hangar skills install --to <folder>`, remove the same folders from that folder too. `hangar skills install` is the only command that puts files in your AI tools' folders. Your AI tools' own sign-ins and settings are untouched, and so is your GitHub login.

## 4. Remove the program

Remove the binary the way you installed it:

```sh
command -v hangar          # shows which one answers
rm ~/.local/bin/hangar     # a release install, in the default folder
cargo uninstall hangar     # an install with cargo
```

If you set `HANGAR_INSTALL_DIR` when installing, remove `hangar` from that folder. If you built from a clone, delete the clone.

## 5. Remove the home

The home is `~/Hangar`, or the folder in `HANGAR_HOME`. It holds your definitions, your databases, every run's record and any exports. Deleting it cannot be undone:

```sh
rm -rf ~/Hangar
```

If you keep your home in git and want the definitions, leave the repository (or copy it) and delete only the runtime folders: `rm -rf ~/Hangar/state ~/Hangar/runs ~/Hangar/live ~/Hangar/exports`. These hold the databases, alert tokens and run records.

The demo homes made by `hangar test` are separate folders, in a temporary folder unless you gave `--dir`. Delete any you still have.

## What Hangar does not remove for you

Hangar made these only because you asked, and they are yours:

- **Folders your automations wrote to.** A `capabilities.paths` entry with `write` lets a run change that folder, and what it wrote stays.
- **Git clones your knowledge packs read.** A pack with `pull: true` updated a clone you made. The clone is yours and stays.
- **Anything an approved draft did.** A comment posted, a label added or a message sent is not undone by removing Hangar.

## Check that it is gone

```sh
command -v hangar                           # nothing
ls ~/Applications/Hangar.app                # no such file
ls ~/Hangar                                 # no such file
ls ~/.claude/skills ~/.agents/skills        # no hangar-* folders
```

## Next steps

- [Install Hangar again](../getting-started.md#install): a fresh start takes one command.
- [The home folder](home-folder.md): what you are deleting, file by file.
- [Backup and restore](backup-and-restore.md): keep a copy first.
- [Troubleshooting](troubleshooting.md): if something did not go as described here.
