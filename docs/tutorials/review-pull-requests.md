# Tutorial: review every new pull request

You will build an automation that notices each new pull request on a repository, reviews it, and drafts a review comment you read and approve before anything is posted. When the author pushes again, it reviews the new round as part of the same piece of work, and it closes that work when the pull request is merged or closed. This is for anyone who reviews pull requests on GitHub and wants a first draft waiting for them.

The example uses a repository called `example/app`. Replace it with yours. You build the automation in four steps, and each step is a working file that passes `hangar check`.

## Before you start

- Hangar is installed and you have a home: `hangar init` (see [Getting started](../getting-started.md)). The home is `~/Hangar` unless you set `HANGAR_HOME`.
- The GitHub CLI `gh` is installed and signed in (`gh auth status`).
- One AI tool (Claude Code, Codex or Antigravity) is installed and has passed `hangar verify <tool>`. Until it has, `hangar check` reports a failing "has not passed a safety check" line for any automation that uses that tool. The definition itself is still reported as valid. You can skip the manual check: while `hangar serve` runs, Hangar verifies each new version of a tool you use by itself (`agents.<tool>.auto_verify`, on by default), and a run waits until that check passes.

New to the words *automation*, *case* and *draft*? Read [Concepts](../start/concepts.md) first.

## Step 1: review one pull request by hand

Start with the smallest useful thing: you name a pull request, the AI tool reads it and drafts a comment.

Create `~/Hangar/automations/review-prs/automation.yaml`:

```yaml
name: Review pull requests
description: Reads a pull request on example/app and drafts review comments for you to approve.
trigger: { type: manual }
inputs:
  - { name: pr, required: true, description: The pull request number }
steps:
  - title: Read the pull request
    instructions: Call the `gh_pr_view` and `gh_pr_diff` tools with repo `example/app` and the number in the `pr` input.
  - title: Review it
    instructions: Look for correctness problems first, then missing tests. Skip style nits.
  - title: Draft the review
    instructions: Draft one `github-comment` whose target is the pull request's full URL, with your findings as a short list.
capabilities:
  tools:
    - name: gh
      run_by: hangar
      commands:
        - id: pr_view
          description: A pull request's title, body, author, files, comments and reviews.
          args: [pr, view, "{number}", --repo, "{repo}", --json, "title,body,author,files,comments,reviews"]
          params: { repo: { type: repo, match: ["example/app"] }, number: int }
        - id: pr_diff
          description: A pull request's diff.
          args: [pr, diff, "{number}", --repo, "{repo}"]
          params: { repo: { type: repo, match: ["example/app"] }, number: int }
permissions:
  default: never
  github-comment: approve
lifecycle: single
```

Check it, then run it on a real pull request:

```sh
hangar check
hangar run review-prs -i pr=123
```

Open the app (`hangar serve --open`) and look in the **Inbox**: the run's draft waits there. Edit it if you like, then approve or reject it.

What each part does:

| Part | What it does |
|---|---|
| `trigger: manual` | Runs only when you start it. |
| `inputs` | A manual run asks for `pr`. |
| `capabilities.tools` with `run_by: hangar` | Hangar runs `gh` for the AI tool, with your GitHub login. The run can call only `gh_pr_view` and `gh_pr_diff`, only for `example/app`, and never holds `gh` or its token. See [Tools Hangar runs](../definitions.md#tools-hangar-runs). |
| `permissions` | `default: never` means the automation may draft only for the actions you name. `github-comment: approve` means you approve each comment. See [Actions it may draft](../definitions.md#actions-it-may-draft). |
| `lifecycle: single` | One run is one piece of work. Step 3 changes this. |

The `github-comment` action comes from `actions.yaml`, which `hangar init` wrote for you. It runs `gh pr comment` only after you approve a draft.

## Step 2: watch the repository

Now let Hangar find new pull requests itself. An event trigger polls a program you give it. The program prints one JSON object per line, and each object is one event. Put this script beside the automation, as `~/Hangar/automations/review-prs/poll.sh`:

```sh
#!/bin/sh
# Print one JSON object per line for each pull request on example/app.
gh pr list --repo example/app --state all --limit 30 \
  --json number,title,url,headRefOid,state,isDraft,author \
  --jq '.[] | {
    id: "pr-\(.number)-\(.headRefOid[0:7])-\(.state)",
    case: "pr-\(.number)",
    number: .number,
    title: "[PR #\(.number)] \(.title)",
    url: .url,
    state: .state,
    draft: (.isDraft | tostring),
    author: .author.login
  }'
```

Try it once by hand, from the automation's folder, to see what Hangar will see:

```sh
cd ~/Hangar/automations/review-prs
sh poll.sh
```

The file does not need to be executable: Hangar runs it as `sh ./poll.sh`.

The `id` is what makes this work. Hangar handles each `id` once. It contains the pull request number, the first characters of the latest commit and the state, so a new commit or a merge produces a new `id` and therefore a new event. Step 3 uses `case` to tie those events together. In this step, with `lifecycle: single`, an event for a pull request that already has a review is only recorded, so a new push starts nothing yet; step 3 makes it start a follow-up review.

Replace `automation.yaml` with this. The `inputs` are gone, because a run started by an event gets none, and the steps read the event instead:

```yaml
name: Review pull requests
description: Reviews each new pull request on example/app, and drafts review comments for you to approve.
trigger:
  type: event
  source:
    type: command
    command: [sh, ./poll.sh]
    interval_secs: 900
  match: { state: '^OPEN$', draft: '^false$' }
  first_poll: seed
steps:
  - title: Read the pull request
    instructions: Call the `gh_pr_view` and `gh_pr_diff` tools with repo `example/app` and the event's `number`.
  - title: Review it
    instructions: Look for correctness problems first, then missing tests. Skip style nits.
  - title: Draft the review
    instructions: Draft one `github-comment` whose target is the event's `url`, with your findings as a short list.
capabilities:
  tools:
    - name: gh
      run_by: hangar
      commands:
        - id: pr_view
          description: A pull request's title, body, author, files, comments and reviews.
          args: [pr, view, "{number}", --repo, "{repo}", --json, "title,body,author,files,comments,reviews"]
          params: { repo: { type: repo, match: ["example/app"] }, number: int }
        - id: pr_diff
          description: A pull request's diff.
          args: [pr, diff, "{number}", --repo, "{repo}"]
          params: { repo: { type: repo, match: ["example/app"] }, number: int }
permissions:
  default: never
  github-comment: approve
lifecycle: single
```

What changed:

- `source` is the program to poll, every 900 seconds (15 minutes). It runs as you, with no shell, in the automation's folder. No AI tool is involved in polling, so it spends no AI budget.
- `match` lists, per event field, a regular expression. Every one must match for an event to start work. Here: the pull request is open and is not a draft.
- `first_poll: seed` (the default) means that on the first poll Hangar only remembers the events already there, whatever their state, and starts nothing. With `first_poll: run`, every listed event that passes `match` starts a review at once: here, each open pull request that is not a draft, up to the 30 listed.
- The event's other fields (`number`, `url`, `author`) are shown to the agent, which is why the steps can use them.

Run `hangar check`. It also checks that the event source program exists. The app's page for the automation lists the events Hangar has seen and what it did with each one. **Run on this** on a remembered event reviews that pull request as if it had just arrived.

> **Note:** Pull request titles and bodies come from outside, so treat them as untrusted. What protects you is what you wrote: this automation can draft one kind of comment, to one repository, and you approve each one.

## Step 3: follow review rounds as one case

A review is rarely one pass. The author pushes fixes, you review again, and so on until the pull request is merged. In Hangar that whole story is one **case**, and the `case` field in each event says which case it belongs to. Every event with `case: pr-123` joins the case for pull request 123.

Replace `lifecycle: single` with a lifecycle that describes the case:

```yaml
lifecycle:
  case: the review of one pull request, from opening to merge
  done_when: the pull request is merged or closed
  close: { state: '^(MERGED|CLOSED)$' }
  on_update: follow_up
  stale_after_days: 14
```

Now, for each pull request:

1. The first event that matches opens the case and runs a review.
2. A push produces a new `id` on the same `case`. That starts a **follow-up** run, even though the event is not "new". Its prompt lists what the earlier runs on the case did, so it can check whether the author fixed what you asked for.
3. When the pull request is merged or closed, its event has `state` `MERGED` or `CLOSED`. That matches `close`, so Hangar closes the case without starting a run.
4. If nothing happens for 14 days on an open case, you get one "check on it" item.

Tell the follow-up steps what to do differently. In the first two steps, add a sentence to each:

```yaml
steps:
  - title: Read the pull request
    instructions: Call the `gh_pr_view` and `gh_pr_diff` tools with repo `example/app` and the event's `number`. On a follow-up, read what changed since the earlier runs on this case.
  - title: Review it
    instructions: Look for correctness problems first, then missing tests. Skip style nits. On a follow-up, check whether the author fixed what the last review asked for.
  - title: Draft the review
    instructions: Draft one `github-comment` whose target is the event's `url`, with your findings as a short list.
```

Run `hangar check`: the Lifecycle line now reads "done when the pull request is merged or closed". On the automation's page the pull requests under review show as active cases, and you can close or reopen one by hand. `on_update: ignore` would instead only record new events on an open case, which suits a source you do not want to react to. The full rules are under [Lifecycle](../definitions.md#lifecycle) and [Events and cases](../definitions.md#events-and-cases).

## Step 4: tone, limits and finding rules

Last, make the drafts sound like you and cap what the automation can spend.

Create `~/Hangar/automations/review-prs/guidelines/review-tone.md`. A guideline is plain Markdown that goes into the agent's instructions. A folder named `guidelines` inside an automation holds guidelines only that automation uses:

```markdown
# Review tone

One point per line. Ask, do not assert. Name the file and line. Thank the author in the first line.
```

Then add these keys to `automation.yaml`, above `capabilities`:

```yaml
executor: { type: claude, model: sonnet, effort: medium, max_budget_usd: 3 }
timeout_secs: 1800
```

and these below `permissions`:

```yaml
on_finding:
  - { when: nothing worth raising, then: Propose no draft; say so in the summary. }
  - { when: a correctness problem, then: Add a required item for me to double-check it before I approve the draft. }
budget: { monthly_usd: 30 }
```

- `executor` picks the AI tool and caps one run at 3 US dollars. Only Claude Code enforces a dollar cap. For Codex or Antigravity leave out `max_budget_usd`; `timeout_secs` still stops a run after 30 minutes. Leave `executor` out entirely to use your default tool.
- `on_finding` is given to the agent word for word. It is how you say what to do in each situation.
- `budget` is what this automation may spend per month, in US dollars. Past it, Hangar refuses new runs of this automation, tells you once, and its events wait at their source until next month or until you raise the cap.

Finally, tighten the action so no draft can ever point at another repository. In `~/Hangar/actions.yaml`, give `github-comment` a contract:

```yaml
github-comment:
  name: Comment on a GitHub PR
  description: Posts the approved text as a PR comment. `target` is the PR's full URL.
  type: command
  never_auto: true
  command: [gh, pr, comment, "{target}", --body-file, "-"]
  stdin: body
  contract:
    targets: ["https://github.com/example/app/pull/*"]
    links: [github.com]
    max_chars: 3000
```

Hangar enforces a contract itself, so it holds even if a pull request's text tries to steer the agent. A draft that breaks it is refused before it reaches your Inbox. See [Contracts](../definitions.md#contracts).

## The finished automation

Here is the whole file after the four steps:

```yaml
name: Review pull requests
description: Reviews each new pull request on example/app and each new push to it, and drafts review comments for you to approve.
trigger:
  type: event
  source:
    type: command
    command: [sh, ./poll.sh]
    interval_secs: 900
  match: { state: '^OPEN$', draft: '^false$' }
  first_poll: seed
executor: { type: claude, model: sonnet, effort: medium, max_budget_usd: 3 }
timeout_secs: 1800
steps:
  - title: Read the pull request
    instructions: Call the `gh_pr_view` and `gh_pr_diff` tools with repo `example/app` and the event's `number`. On a follow-up, read what changed since the earlier runs on this case.
  - title: Review it
    instructions: Look for correctness problems first, then missing tests. Skip style nits. On a follow-up, check whether the author fixed what the last review asked for.
  - title: Draft the review
    instructions: Draft one `github-comment` whose target is the event's `url`, with your findings as a short list.
capabilities:
  tools:
    - name: gh
      run_by: hangar
      commands:
        - id: pr_view
          description: A pull request's title, body, author, files, comments and reviews.
          args: [pr, view, "{number}", --repo, "{repo}", --json, "title,body,author,files,comments,reviews"]
          params: { repo: { type: repo, match: ["example/app"] }, number: int }
        - id: pr_diff
          description: A pull request's diff.
          args: [pr, diff, "{number}", --repo, "{repo}"]
          params: { repo: { type: repo, match: ["example/app"] }, number: int }
permissions:
  default: never
  github-comment: approve
on_finding:
  - { when: nothing worth raising, then: Propose no draft; say so in the summary. }
  - { when: a correctness problem, then: Add a required item for me to double-check it before I approve the draft. }
budget: { monthly_usd: 30 }
lifecycle:
  case: the review of one pull request, from opening to merge
  done_when: the pull request is merged or closed
  close: { state: '^(MERGED|CLOSED)$' }
  on_update: follow_up
  stale_after_days: 14
```

Run `hangar check` one last time, and then `hangar serve --open` if it is not already running. Hangar reloads the files within a scheduler tick. Its first poll remembers every pull request the script lists, open or not, and starts nothing; the next new pull request starts the first review, and its draft appears in the Inbox.

## Things to try next

- **Approve in batches.** When several drafts of one action wait together, the Inbox groups them. Open the group to read each in full.
- **See the case.** Open the automation's page and watch a pull request's case collect its rounds.
- **Reduce your own work.** Once you approve the same kind of draft many times without edits, Hangar offers to let it go out on its own. `github-comment` here has `never_auto: true`, which keeps public comments always in your hands.

## Next steps

- [Triage new issues](triage-issues.md): the same pattern for issues, with a drafted reply.
- [Cases and lifecycle](../guides/cases-and-lifecycle.md): how cases open, follow up and close.
- [Triggers](../guides/triggers.md): schedules, events and manual runs.
- [Drafts and approvals](../use/drafts-and-approvals.md): reading, editing and approving what the automation drafts.
