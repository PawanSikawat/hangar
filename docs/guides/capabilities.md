# Give an automation the least access it needs

`capabilities` is the list of what an automation's runs may read, write, run and reach. This page shows how to choose the smallest set that does the job, how to widen it when a run needs more, and what Hangar enforces whichever AI tool runs it. It is for anyone writing an automation, especially one that reads untrusted text such as mail, issues or web pages.

Why bother: a run can be steered by what it reads. Capabilities limit what a steered run can do, whatever the text said. Drafts, which the next page covers, limit what leaves.

## What you can grant

| Capability | Lets a run | If you leave it out |
|---|---|---|
| `paths` | read or write a folder: `~/src/app: read`, `~/notes/releases: write` | only its own workspace (and the knowledge it links) is writable |
| `tools` | start a program: `jq`, or `{ name: gh, allow: [pr] }` to allow only some subcommands (Claude Code) | no listed programs (what each AI tool does with the list is in [AI tools](../definitions.md#ai-tools)) |
| `network` | reach a list of hosts, or everything with `any` | no hosts |
| `connectors` | use a service from `connectors.yaml` at a level: `github: read` | no connector |
| `secrets` | read a named secret path anyway | never |

Each is a field of [`capabilities`](../definitions.md#automationyaml). An automation also has a private **workspace** per run (`live/slot-<n>/<run>/`, moved to `runs/<run>/workspace` when the run ends). Other runs cannot read it, and it is where `TMPDIR` points.

## Pick the smallest set

Start from nothing and add only what a run proves it needs.

1. **List what the job touches.** Which folders does it read? Which one does it write? Which sites does it call? Which programs?
2. **Grant folders by purpose.** `read` for what it studies, `write` only for the one place it puts results. Grant the narrowest folder, not a parent: `~/src/app`, not `~/src`.
3. **Grant hosts by name.** `network: [github.com]`, never `any` unless the job really needs the whole web (it is shown as "unrestricted network").
4. **Grant programs by name.** Prefer a program that cannot start others (`jq`, `diff`), or a [tool Hangar runs](#let-hangar-run-a-program-that-needs-your-login), to an interpreter such as `python3` or `sh`.
5. **Give connectors the lowest level.** `read` lets it look; `draft` adds drafting; `write` and `destructive` are the high ones. Levels are cumulative.
6. **Run it once and look.** A program or host the automation does not grant shows up on the run page as a refused command. One click adds exactly one plain name, after showing you the change.

The release-notes automation below needs to read a checkout, write one folder, run two programs and reach GitHub. It gets exactly that.

```yaml
name: Release notes draft
description: "Reads the repository checkout and last release's notes, and drafts the notes for the next release for you to approve."
trigger: { type: manual }
inputs:
  - { name: version, required: true, description: The version to write notes for }
steps:
  - title: Collect changes
    instructions: Read the changelog fragments in the checkout and the previous release notes.
  - title: Draft
    instructions: Propose one `note-to-self` draft with the release notes for `version`.
capabilities:
  tools: [jq, diff]
  paths:
    ~/src/app: read
    ~/notes/releases: write
  network: [github.com]
permissions:
  default: never
  note-to-self: approve
lifecycle: single
```

Compare it with what you might type in a hurry:

```yaml
capabilities:
  paths: { ~/Documents: write }
  network: any
  tools: [python3]
```

That run could change any document, send what it read to any host and start any program. `hangar check` says so for the program (see below) and shows "unrestricted network" on the page; the other two it cannot judge, because it cannot know what you meant.

**What the check tells you.** `hangar check` verifies each grant: a program is on your `PATH`, a folder exists (and is writable when granted `write`), a connector's own check passes. It warns about:

```text
! Programs: python3 can start any program, so the list of programs is not a limit for this automation; writes, network and the secret folders stay confined by the sandbox
    fix: Keep its network hosts and write folders tight; drop the interpreter if the job does not need it
```

A program that can start any other (`python3`, `sh`, `node`, `git`, `make`, `tar`, `docker` and more) makes the program list advisory for that automation. What still holds is the sandbox: write folders and network hosts. So when you grant one, keep those two tight. Paths inside a system temp folder (`/tmp`, `/var/folders`) are denied to runs as a whole, and Health warns when you grant one.

## Let Hangar run a program that needs your login

A run never holds your credentials. `gh`, `aws` and `kubectl` need them, so granting the program would not help. Instead, an entry with `run_by: hangar` lists fixed commands that Hangar runs for the automation:

```yaml
capabilities:
  tools:
    - name: gh
      run_by: hangar
      commands:
        - id: pr_view
          description: A pull request's title, body and files.
          args: [pr, view, "{number}", --repo, "{repo}", --json, "title,body,files"]
          params: { repo: { type: repo, match: ["example/*"] }, number: int }
```

The run calls `gh_pr_view` with a repository and a number. Hangar checks the values, builds the arguments, runs the program with its own credentials outside the sandbox and returns the output, labelled as data. The run never holds the program or its token. Hangar-run commands only read: a command that writes (`comment`, `merge`, `push`) or hands out credentials (`gh api`, `gh auth`) is a definition problem. Anything that leaves goes through an [action and a draft](actions-and-permissions.md). Keep `repo` and `match` as narrow as the job. Hangar-run tools work on Claude Code and Codex. See [Tools Hangar runs](../definitions.md#tools-hangar-runs).

## Choose a connector level

A connector is a service in `connectors.yaml`, with the tools each level grants:

```yaml
capabilities:
  connectors: { github: read, gmail: draft }
```

`read` is the default and the one to start with. Never put a generic client such as `gh api` or `curl` in a `read` level: the HTTP method is a flag, so a "read" could write. `hangar check` warns about it. An automation with connectors runs only on Claude Code. See [Connectors](connectors.md).

## Decide what a run may read

Grants decide what a run may write and reach. What it may *read* is the home's `reads` setting in `hangar.yaml`:

| `reads` | A run may read |
|---|---|
| `open` (the default) | anything except Hangar's secret paths (credentials, shell history, browser profiles, Hangar's own `state/`, other runs' files) |
| `granted` | only its workspace, its path grants, the knowledge it links, its automation folder, and what its programs need to start |

```yaml
# hangar.yaml
reads: granted
```

On `open`, a file no grant names can still change what a run does, because the run can read it. Choose `granted` when your automations read untrusted text. Before you switch, Health → **What a run may read** lists, for each automation, the paths its recent runs read outside their grants, with **Add these read grants…** to write the missing `capabilities.paths` lines (shown first, and undoable) and **Switch to granted…**, which names the automations that would lose access. A tool that cannot allow-list reads on your machine has its automations blocked on `granted`, with the reason in Health.

## What Hangar enforces

Whichever AI tool runs it, an automation's runs:

- start only after that tool's installed version passed **Verify safety** (the AI tools page, or `hangar verify <tool>`). Hangar repeats the check when a tool's version changes;
- never read or inherit Hangar's secret paths: the credentials of common tools, your AI tools' own login files, shell history and startup files, browser and chat profiles, keychains, and Hangar's own `state/`. Only an automation's `capabilities.secrets` can lift one, naming it exactly, and Health always warns about it;
- cannot be granted the Hangar home itself: a path grant that contains it is a definition problem, and inside it only reads are allowed;
- reach only the hosts in `network`, and never Hangar's own API;
- get only the variables from Hangar's environment their tool needs; more needs `pass_env` in `hangar.yaml`, with a warning for names that look secret;
- never start with less confinement than the definition asks for: if the AI tool cannot do what the definition grants, Hangar refuses to start the run and says why.

Each tool confines runs with its own controls, built from the same capabilities, and Hangar checks them for each one. The table in [AI tools](../definitions.md#ai-tools) says what each tool enforces for writes, network and programs. Pick the tool with that in view: because Codex and Antigravity cannot limit programs, an automation with connectors or limited programs runs only on Claude Code, and one with tools Hangar runs runs on Claude Code or Codex.

## Narrow it again later

- **Grants never used.** An automation's Learning card shows what its runs were granted but never used (judged over at least 10 successful runs on 5 days in 30). It suggests a lower connector level, and only notes unused programs; you decide.
- **A refused command** on a run page can be added with one click, or ignored.
- **Fix all safe** on Health can narrow a connector level its runs never used.

## Next steps

- [Actions and permissions](actions-and-permissions.md): what leaves, and how you approve it.
- [Health checks](health-checks.md): reading the capability lines in `hangar check`.
- [Connectors](connectors.md): defining the services an automation can use.
- [Reference: automation.yaml](../definitions.md#automationyaml), [AI tools](../definitions.md#ai-tools), [hangar.yaml](../definitions.md#hangaryaml).
