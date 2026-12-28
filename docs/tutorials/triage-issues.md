# Tutorial: triage each new issue

You will build an automation that notices each new issue on a GitHub repository, suggests labels, and drafts a first reply. You read both and approve them before anything reaches GitHub. It is for maintainers who want a first pass on every issue without giving an AI tool the power to post on their behalf.

The example uses a repository called `example/app`. Replace it with yours. If you have not built an event-driven automation yet, [Review every new pull request](review-pull-requests.md) explains the pieces step by step; this page moves faster.

## Before you start

- Hangar is installed and you have a home: `hangar init` (see [Getting started](../getting-started.md)).
- The GitHub CLI `gh` is installed and signed in (`gh auth status`). You need permission to label and comment on the repository.
- An AI tool has passed `hangar verify <tool>`. Until then `hangar check` shows a failing "has not passed a safety check" line for an automation that uses it. The definition is still reported as valid. You can skip the manual check: while `hangar serve` runs, Hangar verifies each new version of a tool you use by itself (`agents.<tool>.auto_verify`, on by default), and a run waits until that check passes.

## What you will create

Three things in your home, and an addition to a fourth:

| File | What it is |
|---|---|
| `automations/triage-issues/poll.sh` | The event source: lists the repository's issues. |
| `automations/triage-issues/guidelines/labels.md` | Your labels and what each means. |
| `automations/triage-issues/automation.yaml` | The automation. |
| `actions.yaml` | Two actions an approved draft can carry out: add labels, and comment. |

## Step 1: the two actions

Hangar never lets an AI tool post to GitHub. It only drafts. When you approve a draft, Hangar runs an **action** you defined, and only that. Add these two to the end of `~/Hangar/actions.yaml`:

```yaml
github-issue-comment:
  name: Comment on a GitHub issue
  description: Posts the approved text as an issue comment. `target` is the issue's full URL.
  type: command
  never_auto: true
  command: [gh, issue, comment, "{target}", --body-file, "-"]
  stdin: body
  contract:
    targets: ["https://github.com/example/app/issues/*"]
    links: [github.com]
    max_chars: 3000
    only_for: [triage-issues]

github-issue-labels:
  name: Add labels to a GitHub issue
  description: Adds the labels in the draft's subject (comma separated) to the issue. `target` is the issue's full URL; the body says why.
  type: command
  never_auto: true
  command: [gh, issue, edit, "{target}", --add-label, "{subject}"]
  contract:
    targets: ["https://github.com/example/app/issues/*"]
    only_for: [triage-issues]
```

What matters here:

- `command` is the program Hangar runs, with no shell. `{target}` and `{subject}` are filled in from the draft, each as exactly one argument. The comment text goes in on standard input (`stdin: body`) rather than on the command line.
- `contract` is checked by Hangar, not by the AI tool. A draft whose target is not an issue of `example/app`, whose comment links anywhere but GitHub, or that comes from another automation (`only_for`) is refused. See [Contracts](../definitions.md#contracts).
- `never_auto: true` means Hangar never offers to send these on their own, however many you approve.

The labels draft uses the **subject** for the labels (`bug,needs-repro`) and the body for the reason. Labels that do not exist on the repository make `gh` fail; an approved action that fails becomes a required item with the approved text attached, so nothing is lost.

## Step 2: tell it your labels

A guideline is plain Markdown that goes into the agent's instructions. Create `~/Hangar/automations/triage-issues/guidelines/labels.md`. A `guidelines` folder inside an automation holds guidelines only that automation uses:

```markdown
# Labels

Use only these labels. Pick at most two.

- `bug`: something that worked and now does not, or a crash.
- `feature`: a request for new behaviour.
- `question`: the reporter needs help using the project.
- `needs-repro`: a bug report without steps to reproduce it.
- `docs`: the documentation is wrong or missing.
```

Use your own labels, spelled exactly as they are on the repository.

## Step 3: the event source

Create `~/Hangar/automations/triage-issues/poll.sh`:

```sh
#!/bin/sh
# Print one JSON object per line for each issue on example/app.
gh issue list --repo example/app --state all --limit 30 \
  --json number,title,url,state,author \
  --jq '.[] | {
    id: "issue-\(.number)-\(.state)",
    case: "issue-\(.number)",
    number: .number,
    title: "[Issue #\(.number)] \(.title)",
    url: .url,
    state: .state,
    author: .author.login
  }'
```

Each issue gives one event when it opens, and a second one with a new `id` when its state changes (to `CLOSED`). The `case` ties them together. Try it from the automation's folder (`cd ~/Hangar/automations/triage-issues && sh poll.sh`) to see what Hangar will see. The file does not need to be executable: Hangar runs it as `sh ./poll.sh`.

## Step 4: the automation

Create `~/Hangar/automations/triage-issues/automation.yaml`:

```yaml
name: Triage issues
description: Triages each new issue on example/app. It suggests labels and drafts a first reply, both for you to approve.
trigger:
  type: event
  source:
    type: command
    command: [sh, ./poll.sh]
    interval_secs: 900
  match: { state: '^OPEN$' }
  first_poll: seed
executor: { type: claude, model: sonnet, effort: low, max_budget_usd: 1 }
steps:
  - title: Read the issue
    instructions: Call `gh_issue_view` with repo `example/app` and the event's `number`.
  - title: Decide
    instructions: Choose the labels from the labels guideline. Decide whether the issue has what a maintainer needs (version, steps, expected and actual result).
  - title: Draft the labels
    instructions: Draft one `github-issue-labels` whose target is the event's `url`, whose subject is the chosen labels separated by commas, and whose body says in one sentence why.
  - title: Draft the reply
    instructions: Draft one `github-issue-comment` whose target is the event's `url`. Thank the reporter, say what you understood, and ask for what is missing. Draft no reply when the issue is already complete and clear.
capabilities:
  tools:
    - name: gh
      run_by: hangar
      commands:
        - id: issue_view
          description: An issue's title, body, author, labels and comments.
          args: [issue, view, "{number}", --repo, "{repo}", --json, "title,body,author,labels,comments"]
          params: { repo: { type: repo, match: ["example/app"] }, number: int }
permissions:
  default: never
  github-issue-labels: approve
  github-issue-comment: approve
on_finding:
  - { when: the report looks like a security problem, then: Draft no public reply. Add a required item for me with the reason. }
  - { when: the issue duplicates an open one, then: Say so in the draft reply and link the older issue. }
budget: { monthly_usd: 15 }
lifecycle:
  case: the triage of one issue, from opening to close
  done_when: the issue is closed
  close: { state: '^CLOSED$' }
  on_update: ignore
  stale_after_days: 14
```

Check it, and look for `✓ Definition: valid` under `automation:triage-issues`:

```sh
hangar check
```

What each part does:

| Part | What it does |
|---|---|
| `trigger.match` | Only open issues start work. Closed ones are seen but ignored. |
| `first_poll: seed` | The first poll only remembers the issues already there, so you are not handed a review of the whole backlog. Use `run` to triage them all. |
| `capabilities.tools` | The run can read one issue at a time, only on `example/app`, through `gh` with your login. It cannot write anything. See [Tools Hangar runs](../definitions.md#tools-hangar-runs). |
| `permissions` | It may draft exactly the two actions from step 1. Every other action is refused. |
| `on_finding` | Rules given to the agent word for word, for the cases you care about. The first keeps a possible vulnerability out of a public comment. |
| `lifecycle` | One issue is one case. The `CLOSED` event closes it without a run. `on_update: ignore` means later events on an open case are only recorded. |

> **Note:** The issue's text is written by someone else. What protects you is what you configured: the contract on each action, the two permissions, and your approval. Read each draft before you approve it.

## Try it and read the drafts

The poll runs every 15 minutes while `hangar serve` is running (`hangar serve --open`). To try it right away, open the automation's page in the app, find a remembered issue in its events list, and press **Run on this**. That runs your AI tool once, so it spends a little of your budget.

In the **Inbox** you will see two drafts for the issue: one for labels and one for the reply. Open each:

- The labels draft shows the issue URL as its target, the labels as its subject and the reason as its text. Approve it and Hangar runs `gh issue edit`.
- The reply draft shows its full text and the contract ticked against it. Edit the words, then approve.

Reject a draft, with a reason, if it is wrong. Your rejections and edits are remembered, and Hangar may suggest a rule for a guideline from them (you decide).

## Make it yours

- **Follow the conversation.** Right now an issue is triaged once. To get a follow-up run when the reporter answers, change `on_update` to `follow_up` and make the event `id` change with each comment that is not yours. In `poll.sh`, add `comments` to `--json` and build the id from the count of comments by someone else:

  ```text
  id: "issue-\(.number)-\(.state)-\(.comments | map(select(.author.login != "your-login")) | length)"
  ```

  Without the filter, your own approved reply would start another run.
- **Reuse a team style.** Put your tone rules in a shared guideline (`guidelines/<id>.md`) and list it under `guidelines:` in the automation. See [Guidelines](../guides/guidelines.md).
- **Teach it your docs.** A knowledge pack over your documentation lets it link the right page in a reply. See [Ask a question of your docs](ask-your-docs.md).

## Next steps

- [Review every new pull request](review-pull-requests.md): the same pattern with review rounds.
- [Actions and permissions](../guides/actions-and-permissions.md): contracts, policies and what an approval does.
- [Drafts and approvals](../use/drafts-and-approvals.md): reading and deciding drafts.
- [Findings and items](../guides/findings-and-items.md): what the agent's rules and required items do.
