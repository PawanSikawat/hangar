# Backup and restore

Your Hangar home holds two kinds of things: definitions you wrote, and a history Hangar recorded. This page shows what to back up, how to copy the database safely while Hangar runs or while it is stopped, how to restore, and how to move a home to another computer. It is for anyone who wants their setup and their history to survive a dead disk or a new laptop.

Before you start, read [The home folder](home-folder.md) for what each file is.

## What to back up

| What | Where | If you lose it |
|---|---|---|
| Definitions | `hangar.yaml`, `connectors.yaml`, `actions.yaml`, `profile.yaml`, `triage.md`, `analyse.md`, `automations/`, `skills/`, `guidelines/`, `knowledge/` | Your setup is gone. Keep these in git: see [What to keep in git](home-folder.md#what-to-keep-in-git). |
| The main database | `state/hangar.db` | Every run, draft, case, action item, decision, the audit log and the spend ledger. Without it you start with an empty history. |
| Derived values | `state/derived.db` | Values derived from knowledge packs. They are made again on the next refresh, which can cost a little. |
| The knowledge index | `state/knowledge.db` | Hangar indexes your sources again, but the recorded versions of each section are lost, and so are your approvals of remote sources: press **Reindex** on each pack to approve them again. |
| Alert settings | `state/alerts.json` | Your digest time, quiet hours and the tokens of chat channels. Set up again on the Alerts page. |
| Away period | `state/away.json` | The away period you set, if one is active. Set it again with **Away**. |
| Run records | `runs/` | The prompts, transcripts and workspaces of past runs. The database still knows the runs happened. Optional, and the largest part. |

You do not need to back up `live/` (runs in progress), `exports/` (copies of data you made yourself, if you want them, keep them), the lock files, or `state/authority` (signed-in browsers: run `hangar open` again on the new home).

## Back up the database while Hangar runs

Do not copy `state/hangar.db` with `cp` while Hangar is running. The database is in WAL mode, so the newest changes sit in `hangar.db-wal` beside it, and a plain copy of one file can be missing them or be inconsistent.

Use SQLite's own backup instead. It reads a consistent snapshot while Hangar keeps working and writes one complete file. The `sqlite3` program comes with macOS and most Linux systems; it is not part of Hangar.

```sh
sqlite3 ~/Hangar/state/hangar.db ".backup '/path/to/backups/hangar.db'"
```

Do the same for `knowledge.db` and `derived.db`. Check a copy with:

```sh
sqlite3 /path/to/backups/hangar.db "PRAGMA integrity_check;"
```

It prints `ok`. A backup made this way is an ordinary file with default permissions: put it in a folder only you can read (it holds the mail, issues and work your automations handled).

### A script for all of it

This script saves the databases, the definitions and the small settings files into a new, dated folder. It leaves out `runs/`, `live/` and `exports/`. Save it as `hangar-backup.sh`:

```sh
#!/bin/sh
# Usage: sh hangar-backup.sh /path/to/backups
set -eu
SRC="${HANGAR_HOME:-$HOME/Hangar}"
DEST="$1/hangar-$(date +%Y%m%d-%H%M%S)"
umask 077
mkdir -p "$DEST/state"

# The databases: SQLite's own online backup, safe while Hangar runs.
for db in hangar knowledge derived; do
  [ -f "$SRC/state/$db.db" ] && sqlite3 "$SRC/state/$db.db" ".backup '$DEST/state/$db.db'"
done

# The definitions: everything except the runtime folders.
tar -C "$SRC" -cf - --exclude='./state' --exclude='./runs' --exclude='./live' --exclude='./exports' . | tar -C "$DEST" -xf -

# Small settings files kept in state/.
for f in alerts.json away.json; do
  [ -f "$SRC/state/$f" ] && cp -p "$SRC/state/$f" "$DEST/state/"
done
echo "Backed up $SRC to $DEST"
```

```sh
sh hangar-backup.sh ~/Backups/hangar
```

Run it from a scheduler you already use (cron, launchd) if you want it regular. Copy the result somewhere off this computer, such as an external disk or an encrypted cloud folder, since a backup on the same disk does not survive a dead disk.

To keep run records too, copy `runs/` as well (`cp -R ~/Hangar/runs "$DEST/"`). Runs that are still going may be copied half written, which only matters for those runs.

## Stop Hangar

Press Ctrl+C in the terminal where `hangar serve` runs (see [Keep Hangar running](always-on.md#start-and-stop-hangar)). Runs that are going end as `cancelled`, so wait for them to finish, or press **Pause everything** in the menu bar app first and let the running ones end.

If the menu bar app started Hangar (**Start Hangar**, or **Start Hangar at login**), there is no terminal: its output goes to `state/serve.log`. Quitting the app does not stop Hangar, and the app's menu has no item that does. While Hangar runs it keeps its process id in `state/serve.json`. Check that the process is Hangar, then stop it with `kill`, which sends the same signal as Ctrl+C:

```sh
pid=$(sed -n 's/.*"pid": *\([0-9][0-9]*\).*/\1/p' ~/Hangar/state/serve.json)
ps -p "$pid" -o command=     # should show a hangar program ending in: serve
kill "$pid"
```

Use your home's path if it is not `~/Hangar`. If `state/serve.json` is not there, Hangar is not running. If `ps` prints nothing or another program, the file is left over from a crash: do not `kill` anything. A few seconds after Hangar stops, the app's menu offers **Start Hangar** again.

## Back up while Hangar is stopped

If you stop Hangar first, you can copy the whole folder.

```sh
cp -Rp ~/Hangar ~/Backups/hangar-copy
```

Copy any `hangar.db-wal` and `hangar.db-shm` files along with the database if they are present: they hold changes not yet folded into the main file. If you are unsure, still use `sqlite3 ... .backup`: it works the same on a stopped database.

## Restore

1. [Stop Hangar](#stop-hangar), whichever way it was started.
2. Put the current home aside rather than deleting it: `mv ~/Hangar ~/Hangar.old`.
3. Create the new home from your backup:

   ```sh
   mkdir ~/Hangar
   cp -R /path/to/backups/hangar-20261228-090000/. ~/Hangar/
   mkdir -p ~/Hangar/state ~/Hangar/runs
   chmod 700 ~/Hangar/state ~/Hangar/runs
   ```

   If you also saved `runs/`, copy it into place.
4. Only if you copied a database into a home that already had one, instead of into the new folder from step 3: delete the old `state/hangar.db-wal` and `state/hangar.db-shm` first (and the same for `knowledge.db` and `derived.db`). A leftover log from the old database must never be applied to the restored one. With the steps above, the new folder has none.
5. Check it, then start Hangar:

   ```sh
   hangar check
   hangar serve --open
   ```

`hangar check` reports a definition that does not load and every health check. Hangar opens each database and brings its schema up to date; it refuses a database written by a newer Hangar than the one you run (see [Upgrading](upgrading.md#roll-back-to-an-earlier-version)).

Without a `runs/` folder in the backup, past runs still list in the app but their prompts and transcripts are gone. Event sources that watch something (a repository, a mailing list) remember in the database which events they have seen. Restoring the database means they do not run on old events again.

## Move a home to another computer

1. **Install Hangar** on the new computer: [Install](../getting-started.md#install). Use the same version as the old one, or a newer one, never an older one (see [Upgrading](upgrading.md)).
2. **Back up** the old home as above, and copy the backup to the new computer, or clone your git repository of definitions.
3. **Restore** it into `~/Hangar` (or any folder, with `HANGAR_HOME`) as in the section above. The folder does not have to have the same path: a home restored under another name opens normally.
4. **Sign in again where it matters:**
   - Your AI tools: sign in to each, then run `hangar verify <tool>`. A tool must pass its safety check on each machine before it runs anything.
   - The GitHub CLI: `gh auth login`.
   - The app: `hangar serve --open`, or `hangar open` to sign a browser in. Browser sessions do not move with the home.
   - The menu bar app, on a Mac: `hangar app install`. It is built for one binary and one home, so it must be built again.
5. **Fix what points at the old machine.** Run `hangar check`. Look at absolute paths in `hangar.yaml` (`agents.<tool>.binary`, for example), in `capabilities.paths` and in knowledge sources (`path: ~/src/project`). Folders of clones must exist on the new computer, and a `git` source needs the clone itself.
6. **Stop the old one.** Do not run two Hangars on the same accounts: a repository or a mailbox would be watched twice and drafts would be duplicated. The lock that protects a home (`state/hangar.lock`) works within one computer only.

If you move the definitions only, without the database, remember what the first poll of an event trigger does. `first_poll: seed` (the default) remembers the existing events and runs none. `first_poll: run` runs every event it finds. On a fresh database that can mean a review or reply for each item the source lists.

To move one automation rather than a whole home, use `hangar export` and `hangar import`: see [Moving an automation to another home](../definitions.md#moving-an-automation-to-another-home-89).

## Next steps

- [The home folder](home-folder.md): what each file is, and what is secret.
- [Upgrading](upgrading.md): take a backup first, and how to roll back.
- [Keep Hangar running](always-on.md): stopping and starting Hangar.
- [Uninstall](uninstall.md): removing a home when you are done with it.
