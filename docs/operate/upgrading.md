# Upgrading

This page shows how to move Hangar to a newer version, what happens to your home when you do, how to update the macOS menu bar app, and how to go back to an earlier version. It is for anyone who already runs Hangar.

Upgrading is safe to do often: your definitions are plain files that the new version reads as they are, and your databases are updated by the new version the first time it opens them. The one thing to plan for is rolling back, because a database that a newer version has updated cannot be opened by an older one. A backup before the upgrade covers that.

## Before you upgrade

1. See which version you have: `hangar --version`.
2. Make a backup. At least the databases: see [Backup and restore](backup-and-restore.md).
3. Let running work finish. Stopping Hangar ends runs that are going as `cancelled`. The app's **Runs** page shows what is running.
4. [Stop Hangar](backup-and-restore.md#stop-hangar) before you run the installer (below). A new `hangar` command, even `hangar check`, updates the databases when it opens them, and an old Hangar that is still running would then be working on a database it does not know.

## Upgrade a release install

Run the installer again. It installs the latest release over the old binary:

```sh
curl -fsSL https://github.com/hangar-ops/hangar/releases/latest/download/install.sh | sh
```

The installer downloads the archive for your machine, checks its SHA-256 and where it was built, and tests that the new binary runs before it replaces anything. It puts the file in `~/.local/bin` unless you set `HANGAR_INSTALL_DIR`; use the same folder as the first time, so that you do not end up with two copies (`which hangar` says which one answers). If the download or a check fails, the old `hangar` is left as it was. The details, and what the checks need (the GitHub CLI), are in [Getting started](../getting-started.md#install).

It prints the version it installed and the full path (your home folder is written out, not as `~`):

```text
Installed hangar 0.1.2 to /home/alex/.local/bin/hangar
```

The new binary replaces the file on disk, but a Hangar that is still running keeps running the old code. If you did not stop it before installing, stop it now ([how](backup-and-restore.md#stop-hangar)) and do not run other `hangar` commands until you have. Then start it again: `hangar serve --open`, or **Start Hangar** from the menu bar app.

## Upgrade a source install

If you installed with `cargo` (Rust 1.89 or newer), run the same command again. It builds the latest commit:

```sh
cargo install --git https://github.com/hangar-ops/hangar hangar
```

If you built from a clone, update the clone and build again:

```sh
cd /path/to/hangar
git pull
cargo build --release
```

The program is then `target/release/hangar`. Restart Hangar as above, from the new binary.

## What happens to your home

**Databases are migrated when Hangar opens them.** There is nothing for you to run. The state database keeps its version number inside the file, and a newer Hangar applies each missing step in order, each in its own transaction. If two Hangar processes open an old home at once, one applies a step and the other waits and finds it done. `hangar check`, `hangar run` and `hangar serve` all open the database, so the first of them after an upgrade does it.

The other two databases follow the same rule. The knowledge index may be rebuilt from your sources the first time if its layout changed. If a knowledge pack's page then says a source waits for you, press **Reindex**.

**Definitions are not rewritten.** Hangar does not edit your files because of an upgrade. After one, run:

```sh
hangar check
```

A new version can be stricter than the old one, and unknown fields are errors. If a file no longer loads, the line under it says why and, when Hangar can fix it, shows a `fix:` line. `hangar check --fix` applies the fixes that only change wording (each shown as a diff). A fix that changes capabilities, triggers or permissions is shown but not applied until you add `--yes`: `hangar check --fix --yes`. Read those diffs first. The reference for the version you run is `hangar docs`.

**Safety checks.** An AI tool must pass **Verify safety** for its installed version, on this machine, before it runs anything. The check is tied to the tool's version, not to Hangar's, so an upgrade of Hangar alone does not ask for a new one. If `hangar check` reports that a tool has not passed a safety check, run `hangar verify <tool>`; it is one short run that costs about a cent. `hangar verify` without a tool shows each tool's state. You can also leave it to Hangar: while `hangar serve` runs, it verifies a new version of a tool you use by itself (`agents.<tool>.auto_verify`, on by default), and a run that needs the tool waits until the check passes.

**Autopilot offers.** Hangar's version is one of the things Hangar compares when it counts approvals toward offering to send drafts on their own, so after an upgrade that count starts again. Drafts you decide are still decided by you.

## Update the menu bar app (macOS)

The menu bar app is built on your Mac from sources inside the `hangar` binary, so it has a version of its own and does not update by itself.

- **After a release install:** `install.sh` updates the app for you when it is installed. You see `Updating the menu bar app to this version...`. If that fails it says so and the app keeps working with its old version. Building needs Apple's Command Line Tools (`xcode-select --install`). Run `hangar app install` to try again.
- **After a source install:** run `hangar app install` yourself. Running it again updates the app in `~/Applications`.
- **To see where you are:** `hangar app status` prints the installed version. If it is not the version of the binary, it says `not this Hangar's: run hangar app install`. The app's page under Settings → **Menu bar app** shows the same, with a warning while the app is older than Hangar.

The installer never installs the app if you did not have it. It prints a one-line hint instead.

## Roll back to an earlier version

You can install an older release by naming its tag:

```sh
HANGAR_VERSION=v0.1.2 sh install.sh
```

Download `install.sh` first (`curl -fsSLO https://github.com/hangar-ops/hangar/releases/latest/download/install.sh`) and run it with the variable set. `HANGAR_INSTALL_DIR` works the same way. The installer checks the older release like any other. Some releases have no build for some platforms: v0.1.0 and v0.1.1 have no Linux ARM64 build. For such a release the installer says so and installs nothing.

Then restart Hangar. What happens next depends on whether the newer version already updated your databases:

- **It did not open them** (you upgraded and rolled back before starting it, or the version only changed code): the older Hangar starts normally.
- **It did.** The older one stops with a message of this form, naming the database:

  ```text
  the state database was written by a newer Hangar (schema 62, this one knows 61); install the newer version
  ```

  The older version will never run against a database from a newer one. Restore the backup you made before the upgrade: [stop Hangar](backup-and-restore.md#stop-hangar), put the old `state/hangar.db`, `state/knowledge.db` and `state/derived.db` back (delete any `-wal` and `-shm` files beside them first), and start the old version. Anything recorded after the backup is not in it. The steps are in [Restore](backup-and-restore.md#restore). Keep the newer databases too (`mv state state.newer`), in case you upgrade again.

If you rolled back a Mac that has the menu bar app, run `hangar app install` with the older binary, so that the app matches it.

## Next steps

- [Backup and restore](backup-and-restore.md): the backup to take before you upgrade.
- [Keep Hangar running](always-on.md): stopping and starting Hangar.
- [Troubleshooting](troubleshooting.md): install and check errors, and what they mean.
- [Uninstall](uninstall.md): removing Hangar altogether.
