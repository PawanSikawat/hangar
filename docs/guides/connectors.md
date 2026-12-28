# Connect an automation to a service

A connector is how an automation reaches a service such as your mail, an issue tracker or a document store. This page shows you how to define one in `connectors.yaml`, how to grant it to an automation at the right level, and where sign-ins and secrets live. It is for anyone whose automation needs to read from, or write to, something outside your computer.

## What a connector is

A connector is an entry in `connectors.yaml`, in the root of your home. It has no built-in kinds. Hangar does not ship a Gmail or a GitHub integration: each entry lists the tools of an integration you already have, grouped into access levels. An automation is granted an entry at one level, and a run can then use only the tools that level lists.

Two sources of tools work today:

| Source | How its tools are written | Where the sign-in lives |
|---|---|---|
| An integration in your Claude account (Gmail, Google Drive, Atlassian, Notion, Slack and so on) | A Claude Code tool name: `mcp__claude_ai_Gmail__search_threads` | Your Claude account's connector settings |
| A command-line program | A permission rule: `Bash(gh pr view *)` | The program's own login, such as `gh auth login` |

Connectors are **Claude Code only**. An automation that grants one runs only on Claude Code. Naming Codex or Antigravity for it is a definition problem, and "Run with" refuses it. Hangar will never start a run with less confinement than its definition asks for.

## Define a connector

A new home from `hangar init` starts with a `github` and a `gmail` entry. Add your own in the same file:

```yaml
tracker:
  name: Issue tracker
  description: The team's issue tracker, through its MCP server.
  levels:                          # read < draft < write < destructive, cumulative
    read: [mcp__tracker__search_issues, mcp__tracker__get_issue]
    draft: [mcp__tracker__create_issue_draft]
    write: [mcp__tracker__add_comment]
  hosts: [tracker.example.org]     # hosts its tools reach
  check:                           # without one, health reports "unverified"
    name: Tracker reachable
    command: [curl, -sfI, https://tracker.example.org/health]
    remedy: Check the network and the tracker's sign-in.
```

| Key | What it does |
|---|---|
| `name` | What the app shows. Required. |
| `description` | What it is for. |
| `levels` | The tools each access level grants. At least one level is required. |
| `hosts` | The hosts its tools reach. An automation that grants the connector without these hosts in its `network` gets a health warning. |
| `check` | A command Hangar runs to tell the connector works. Its `remedy` is shown when it fails. |

**Levels are cumulative.** There are four, in order: `read`, `draft`, `write`, `destructive`. An automation granted `write` gets every tool listed under `read`, `draft` and `write`. You decide what goes in each level. Hangar reads the order, not the meaning, so put the tools that only look at things under `read`, the ones that make something you can still review under `draft`, and the ones that send, post or change under `write`.

**Keep `read` read-only.** A read level must not allow writes. Never put a generic command such as `gh api` in one, because it can also write. List the read-only subcommands instead (`gh pr view`, `gh search`).

Write each tool by its full name. The claude.ai connectors in the examples here follow `mcp__claude_ai_<Service>__<tool>`.

## Grant it to an automation

An automation names the connectors it may use and the level of each:

```yaml
capabilities:
  connectors: { tracker: read }
  network: [tracker.example.org]
```

Give the least level the job needs. A run that only summarises tickets needs `read`. Check each of these before you grant more:

- Does it need `draft` or `write`, or can it only propose a [draft for your approval](actions-and-permissions.md)? Most outward work should go through an action you approve, not a connector level that lets a run act on its own.
- Does it list the connector's `hosts` in `network`? Health warns when it does not, since the tools could not reach them.
- Is the connector itself ready? `hangar check` runs its `check` and shows it next to the automation:

```text
  ✗ Issue tracker: exit status 6
      fix: Check the network and the tracker's sign-in.
```

Hangar also helps you keep grants small. When an automation's runs never use a level, Hangar can suggest a lower one, and Change writes that one value, with an Undo. Evals and cheaper-model trials always run connectors at `read`, so a test never acts. See [Capabilities](capabilities.md) for the other grants.

## Read GitHub with your own login

A run never reads `gh`'s login (`~/.config/gh` is a secret path), so a connector rule such as `Bash(gh pr view *)` works only where `gh` gets a token another way. To read pull requests as yourself, let Hangar run the command for the automation instead. An entry in `tools` with `run_by: hangar` becomes a fixed tool the run calls by name with checked values. The run never holds `gh` or its token.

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
  network: [api.github.com]
```

The run sees a tool named `gh_pr_view`. Values are checked against `params` before anything starts, so a repository outside `example/*` is refused. See [Tools Hangar runs](../definitions.md#tools-hangar-runs) for the parameter types.

## Where sign-ins and secrets live

Hangar has no logins of its own, and no definition file holds a secret.

- **Claude account connectors** are signed in in your Claude account. Some tools ask for approval on every call (Claude → Settings → Connectors). Hangar answers those prompts itself only while it delivers a draft you approved, and then only for that one call.
- **Command-line programs** keep their own login (`gh auth login`, `aws sso login`). Their files, such as `~/.config/gh` and `~/.aws`, are on the list of secret paths no run may read, and the list covers shell startup files and the AI tools' own credentials too. A run that really needs one names it in `capabilities.secrets`, and Health always warns about it.
- **Environment variables** are not passed to AI tools beyond their own. `pass_env` in `hangar.yaml` adds names, with a warning for names that look secret.
- **Definitions stay clean.** An address in a knowledge `url` may not hold a user, a password or a credential in its query. Your own address, name and handles go in [your profile](profile.md) as `{{profile.key}}`, which is not a secret store.
- **Sharing never carries them.** [An exported bundle](sharing-automations.md) names the connectors an automation needs but never contains `connectors.yaml`, and an export or import that finds a token, a password or a private key stops and names the file.

## Connectors for knowledge and actions

The same entries serve two other pieces:

- A [knowledge source](knowledge.md) of type `gdoc`, `gdrive`, `confluence` or `notion` names a connector whose `read` level lists the exact tools Hangar uses to read. Hangar pins every call: only the calls it planned are allowed, each once.
- An [action](actions-and-permissions.md) that sends mail or writes a page names a connector, and Hangar delivers an approved draft through it.

For example, the entry a Confluence pack reads through:

```yaml
atlassian:
  name: Atlassian
  description: Your Confluence, through the claude.ai Atlassian connector.
  levels:
    read: [mcp__claude_ai_Atlassian__getConfluencePage, mcp__claude_ai_Atlassian__getConfluencePageDescendants]
```

Changing a connector's tools in `connectors.yaml` asks for **Reindex** again on the packs that use it.

## Next steps

- [Capabilities](capabilities.md): the other grants a run needs, and how to keep them small.
- [Actions and permissions](actions-and-permissions.md): send and post through a draft you approve.
- [Knowledge packs](knowledge.md): sources that read through a connector.
- [connectors.yaml in the reference](../definitions.md#connectorsyaml): the file in full.
