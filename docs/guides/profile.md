# Write your address and handles once

Your profile is a short list of named values: your email address, your name, a handle, the mailing list you post to. You write each one once, and every definition that needs it refers to it as `{{profile.<key>}}`. Change the value and every automation, action, skill and guideline that uses it changes with it. This page is for anyone who has typed the same address into more than one file.

## Add your values

From the terminal:

```sh
hangar profile set email alex@example.com --type email
hangar profile set name "Alex Example"
hangar profile set handle alexexample --type handle
```

Or in the app: **Settings → Profile**. Either writes `profile.yaml` in your home:

```yaml
email: { value: "alex@example.com", type: email }
name: { value: "Alex Example", type: text }
handle: { value: "alexexample", type: handle }
```

A value can also be a bare string (`name: Sam Example`), which is the short form for a `text` value. `--description` adds a note about what a value is for.

| `type` | Accepts |
|---|---|
| `text` (default) | one line |
| `email` | one plain address |
| `url` | an `http` or `https` address |
| `handle` | letters, digits, `.`, `_`, `-`, not starting with `-` |

Keys are lowercase letters, digits and `_`, starting with a letter. A value is one line of at most 1 KB, with no `{` or `}`.

> **Note:** A profile is for facts about you, never for secrets. A key named like a credential (`token`, `password`, `key`…), or a value that looks like one, is refused: `hangar profile set badkey token` fails with "looks like a credential". A credential belongs to a Hangar-run tool, which keeps it out of runs ([Capabilities](capabilities.md#let-hangar-run-a-program-that-needs-your-login)).

## Use a value in a definition

Write `{{profile.<key>}}` where the value goes. Quote the YAML value, since a plain scalar cannot start with `{{`.

```yaml
# automation.yaml
name: Pull-request follow-up
description: "Opens a case for each new pull request in example/app, re-checks it when it changes and closes the case when it is merged or closed. Reports to {{profile.name}}."
```

```yaml
# actions.yaml
mail-me:
  name: Mail me a summary
  type: agent
  connector: gmail
  send: mcp__claude_ai_Gmail__send_message
  instructions: "Write a new message to {{profile.email}} with the approved subject and body."
  contract:
    to: ["{{profile.email}}"]
```

Both pass `hangar check`. See where each value is used:

```sh
hangar profile
```

```text
email            alex@example.com                 email action:mail-me (instructions), action:mail-me (contract.to)
handle           alexexample                      handle not used
name             Alex Example                     text automation:pr-follow (description)
```

## Where a reference works

| Works in | Notes |
|---|---|
| an automation's `description`, `steps`, `on_finding`, `lifecycle.case` and `done_when`, its runbook, its local skills and guidelines | filled into the run's prompt |
| a skill's or guideline's `name`, `description` and body | the copy the run reads is filled in; scripts and other files are copied as written |
| commands: an event source, `health` checks, a command `executor`, a command action | an argument that is only a reference must not become a value starting with `-` |
| `actions.yaml`: `name`, `description`, `instructions`, `contract.to` (an `email` value only), `contract.must_contain` and `must_not_contain` | every gate checks the value as it is now |

Anywhere else (an automation's `name`, `inputs`, `match` patterns, paths, hosts, a contract's `targets`, `links` or `only_for`, a knowledge pack), a reference is a definition problem:

```text
✗ automations/b2/automation.yaml: a profile value is used in a field that does not take one (it works in description, steps, on_finding, lifecycle, commands and tool arguments)
```

## What Hangar does with references

- **Checked when the file loads.** A reference to a missing key, or to a value of the wrong type (`contract.to` needs `email`), is a problem in the definition that uses it, and it blocks that automation's runs until fixed. It is never filled in as an empty string. A skill, guideline or action with such a problem blocks the automations that use it.

  ```text
  ✗ automations/b3/automation.yaml: description: {{profile.nokey}} is not in profile.yaml
  ```
- **Only your own text is filled in.** Events, inputs, an agent's drafts, findings and summaries are never touched, even if they contain `{{profile.…}}`. A mail that says `{{profile.email}}` cannot fetch your address.
- **Runs never read `profile.yaml`.** It is denied like Hangar's state. A run sees only the values its own definitions use, already filled in.
- **The files keep the references.** The app shows definitions filled in; editing works on the file as written.

## Change or remove a value

```sh
hangar profile set email alex@work.example.com --type email
hangar profile unset handle
```

A change is checked by type first, written atomically, and undone if any definition would gain a problem. A value still in use cannot be removed: `unset` refuses until nothing uses it. Every change is audited with the key and type, never the value, and a change to a value an automation uses marks that automation's evals as changed since.

## Find values you should have written once

```sh
hangar profile suggest
```

lists addresses written out in more than one definition, with the command to make each a value. It also lists an address a value already holds (`already {{profile.<key>}}`), so you can swap the written-out address for the key:

```text
dev@lists.example.org: written out in automations/sug/automation.yaml, automations/sug2/automation.yaml
  hangar profile set dev_lists dev@lists.example.org --type email
```

It changes nothing; you run the command you want.

## Next steps

- [Actions and permissions](actions-and-permissions.md): `contract.to` with an `email` value.
- [Health checks](health-checks.md): a missing profile key blocks runs.
- [Sharing automations](sharing-automations.md): an exported automation never carries your profile values.
- [Reference: profile.yaml](../definitions.md#profileyaml).
