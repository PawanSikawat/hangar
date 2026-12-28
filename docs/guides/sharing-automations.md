# Share an automation

You can hand an automation to a teammate, or move it to another computer, as one readable file. This page shows you how to export it, what the file carries and never carries, and how to import one safely. It is for anyone who wants to reuse an automation they wrote, or who was sent one.

A file from someone else is outside text. Hangar checks it as text first, shows you everything it asks for, and writes nothing until you accept. The automation arrives paused: its schedule or event source stays quiet until you resume it. A manual automation has nothing to pause, so it runs when you press **Run**.

## Export an automation

```sh
hangar export docs-check
```

```text
Exported docs-check (4 files) to ~/Hangar/exports/docs-check-20261228-172922.hangar.yaml
```

With no `--out`, the file is written under `exports/` in your home, named `<id>-<time>.hangar.yaml`. In the app, use **Export…** on the automation's page.

| Option | What it does |
|---|---|
| `--out FILE` | Write to this file. It must not exist yet. |
| `--with-evals` | Include the automation's evals. They are left out by default, because they keep the text of real events. Hangar warns when you include them. |
| `--not-secret KEY` | Say that a finding is not a secret. See below. |

The file is YAML you can read in an editor before you send it. It starts with two comment lines, then:

```yaml
# A Hangar automation. Run `hangar import <this file>` or drop it on Automations.
# Nothing in it runs until you have read it and accepted it.
hangar_bundle: 1
hangar_version: 0.1.2
exported_at: 2026-12-28T17:29:22Z
automation: docs-check
needs:
  connectors: {}
  profile:
  - name
  machine_paths:
  - file: automation/automation.yaml
    at: capabilities.paths
    path: ~/src/example-app
files:
  automation:
    automation.yaml: |
      ...
```

## What a bundle carries

One automation and what it leans on:

| In the bundle | Notes |
|---|---|
| The automation's folder | `automation.yaml`, its local skills and guidelines, and scripts beside them |
| Global skills it links | The whole skill folder, scripts included |
| Global guidelines it links | |
| Knowledge packs it links | The definition only: `knowledge.yaml`. Not the index and not the sources' contents. |
| The entries of `actions.yaml` it uses | |
| Its evals | Only with `--with-evals` |

A bundle holds at most 1 MiB of text in 256 files. Every text is read raw from your files, so `{{profile.key}}` stays a placeholder and your own values are not filled in.

## What a bundle never carries

- **Secrets.** Never a token, a password, a key or a credential.
- **Your records.** Not `state/`, `runs/`, drafts, run records, counts or the database.
- **Your profile.** Not `profile.yaml`: only the names of the keys it needs.
- **Your settings and connectors.** Not `hangar.yaml` and not `connectors.yaml`. The bundle names the connectors it needs and at what level, and the importing home must have its own.
- **A pack's index and sources.** The importer builds its own.
- **Your evals,** unless you ask.

**What stops an export.** Hangar refuses the export whole and names the file and line, never the value, for any of these:

- a known token shape (`ghp_`, `sk-`, `AKIA`, `xox`, a JWT);
- a link with a user name, password or credential in its query, an `Authorization` or bearer value, a private key block, or `NAME_TOKEN=value`;
- a file named like a secret (`.env`, `id_rsa`, `credentials.json`);
- a symbolic link, a file that is not UTF-8 text, or a hidden or bidirectional character;
- mixed line endings, or an automation that does not load.

```text
Error: not exported: It holds what looks like a secret: automation/automation.yaml line 15: a known token shape.
```

Remove the secret from the file and export again. A long random-looking string that matches no known shape, such as a commit hash or an id, needs your confirmation: the export prints a key for the finding, and `--not-secret KEY` says it is fine. A path under your own user folder is kept as written and warned about. `~/...` travels better.

## Import a bundle

```sh
hangar import docs-check-20261228-172922.hangar.yaml
```

In a terminal, Hangar asks about each thing the bundle needs, one at a time, and the default is no. Without a terminal, such as in a script, it prints every key and writes nothing until you pass the keys you accept:

```text
Documentation link check -> `docs-check`
  Checks the relative links in a docs folder and reports the broken ones, ...
  It arrives paused. Only when you start it.
  [grant] let it read ~/src/example-app  (key path:c7dce4945d681b3c7307924ca918cd1b)
  [grant] let it run grep (any subcommand)  (key program:18a271b57cc0ac4543d597559fdb25f1)
  [grant] let it run sh (any subcommand)  (key program:64b12eb790a0b6e3dc090360e72a6b0b)
  [grant] let it run sed (any subcommand)  (key program:7e58432ee888ab88e1c8f3092110565c)
  [RUNS AS YOU] the file `skills/check-links/scripts/list-links.sh` (5 lines): it may be run, as you  (key runs:bae6a0a53cb470dba18fcfe5e937c16d)
      #!/bin/sh
      ...

Nothing was written. Run again with --accept <key> for each line you allow.
```

```sh
hangar import docs-check-20261228-172922.hangar.yaml \
  --accept path:c7dce4945d681b3c7307924ca918cd1b \
  --accept program:18a271b57cc0ac4543d597559fdb25f1 \
  --accept program:64b12eb790a0b6e3dc090360e72a6b0b \
  --accept program:7e58432ee888ab88e1c8f3092110565c \
  --accept runs:bae6a0a53cb470dba18fcfe5e937c16d
```

```text
Imported `docs-check` paused. Switch it on when you have read it.
```

In the app, use **Import…** on Automations, or drop the file on the list.

| Option | What it does |
|---|---|
| `--as ID` | The id to give the automation. Hangar suggests one. |
| `--accept KEY` | Allow one thing it asks for. Repeat for each. |
| `--pick KIND:ID=CHOICE` | What to do with a name your home already has. For a `skill` or `guideline` the choice is `home` (use yours) or `local` (keep the bundle's as this automation's own copy). For `knowledge` or `action` it is `home` or `rename` (add the bundle's as `<id>-2`). |
| `--not-secret KEY` | Say that a finding is not a secret. |

### What each tick means

Every thing the automation reaches for is its own tick, worked out by the same rules as a change in the app:

- **A grant:** a host, a program, a folder, a secret folder, a connector level, or an action policy. A grant you leave unticked is left out of the file: the entry is rewritten without it and read back before it is written.
- **A program that runs as you:** an event source's command, a command executor, a health check, a tool Hangar runs, a command action, and every file that came with the bundle and can run (a script, anything executable). These are shown in red, each has its own tick, off until you tick it, and there is no "tick all". A health check runs as soon as it is imported, and again at every health check.
- **An action the bundle adds to your home:** `actions.yaml` is shared by every automation, so this has its own tick, off until you tick it.
- **The AI tool it asks for,** and settings that act alone, such as `analyse: auto` or `evals: on_change`.
- **What it earned elsewhere** (an `auto` policy, autopilot, a delayed send) arrives unticked. Trust is earned again in your home.

An event source or a command executor is what starts the automation at all. Leave it unticked and **Import** is off, and Hangar says why.

### What Hangar never does on import

- It never overwrites a name you have. An id that is taken gets the next free one (`docs-check-2`). A global skill or guideline that differs becomes this automation's own copy, or you use yours. A pack or action that differs uses yours or is added as `<id>-2`. One that is the same is linked and nothing is written.
- It never creates what your home lacks. A missing connector, profile key or AI tool is named, and the automation lands with a problem until you add it.
- It never trusts the file. Every path is a validated name, Hangar picks the folder, and every file is created new.
- It never schedules catch-up runs for the time it spent paused. The first time you switch it on, its schedule counts from that moment.

If your home changed between your review and the write (a skill, a pack, an action, an id), nothing is written and you review again. **Undo** puts the exact files back while none was edited since, nothing outside the import uses what it made, and the automation has not run.

## Check it before you turn it on

The automation arrives paused: a schedule does not fire and an event source is not polled until you resume it. A manual automation still runs when you press **Run**, so read it before you do. Use that time:

1. **Read the files.** Open `automations/<id>/automation.yaml`, its steps, its skills and any script. You accepted what they reach for, so read what they do.
2. **Run `hangar check`.** Fix every problem. A missing connector, a profile key that is not set or a folder that does not exist on your machine shows up here. Edit `capabilities.paths` to your own folders.
3. **Reindex each knowledge pack.** A pack that came with the automation waits: nothing is read, pulled or indexed, and a run that links it is blocked by its health check until you click **Reindex** on the Knowledge page. Read its sources first. See [Knowledge packs](knowledge.md).
4. **Set the permissions you want.** Keep outward actions on `approve` until you trust it. See [Actions and permissions](actions-and-permissions.md).
5. **Test it.** Run `hangar eval <id>` if the bundle came with evals, or write one. See [Testing automations](testing-automations.md).
6. **Switch it on.** Press **Resume** on the automation's page. A manual automation has no Resume button: it runs only when you press **Run**.

Also check your AI tool and cost settings: the bundle names the tool it asks for, and your own budgets still apply. See [Costs and limits](costs-and-limits.md).

> **Note:** On a Hangar that runs Codex or Antigravity by default, an automation that needs connectors or limited tool grants runs only on Claude Code. The review says so against your default tool.

## Next steps

- [Testing automations](testing-automations.md): test it before you resume it.
- [Connectors](connectors.md): set up what the bundle names but does not carry.
- [Your profile](profile.md): the values a bundle leaves as placeholders.
- [Moving an automation to another home](../definitions.md#moving-an-automation-to-another-home-89): the bundle format and every rule.
