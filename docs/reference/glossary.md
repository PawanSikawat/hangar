# Glossary

The words Hangar uses in the app and in these docs, A to Z, each with a short meaning and a link to the page that explains it. If you are new, start with [Concepts](../start/concepts.md).

## A

**Action.** A thing an approved draft can carry out, such as posting a reply or running a command. Actions are defined once in `actions.yaml`; each automation's permissions say which it may use and how. See [Actions and permissions](../guides/actions-and-permissions.md).

**Action item.** A to-do a run reports, with an owner: `me` (you, by hand), `agent` (your AI tool can do it), `automation` or `someone` (waiting on another person). See [Findings and items](../guides/findings-and-items.md).

**AI tool.** The program that does the thinking in a run: Claude Code, Codex or Antigravity. Hangar runs it inside the sandbox it controls. The older word for it is agent. See [Choose an AI tool](../start/choose-ai-tool.md).

**Alert.** A message Hangar sends when something needs you, such as a draft waiting or a failed run, to your desktop or a chat. See [Notifications](../use/notifications.md).

**Approve.** Your decision that a draft may go out. Also the middle permission, `approve`, where every draft waits for you. See [Drafts and approvals](../use/drafts-and-approvals.md).

**Audit log.** The record of every decision, change and carried-out action, with the exact text. Its rows are chained by hash, so an edit in the middle can be detected. See [Security model](../operate/security-model.md).

**Auto.** The permission, `auto`, where Hangar carries out a draft without waiting for you. See [Actions and permissions](../guides/actions-and-permissions.md).

**Autopilot.** Letting Hangar send on its own the kind of draft you always approve. Hangar offers it after you have approved ten drafts of one action in a row without changing a word, and nothing changes until you accept. See [Drafts and approvals](../use/drafts-and-approvals.md).

**Away.** A setting for when you are not at your computer: pick when you are back, and Hangar keeps working but stops asking; normal and low alerts are held. See [Notifications](../use/notifications.md).

## B

**Baseline tools.** The short list of ordinary programs (`ls`, `cat`, `grep` and the like) every run may use, set by `baseline_tools` in `hangar.yaml`. See [Capabilities](../guides/capabilities.md).

**Budget.** A cap in US dollars on what AI-tool calls may cost, per month for the home or for one automation, and per run on Claude Code. See [Costs and limits](../guides/costs-and-limits.md).

## C

**Capabilities.** What an automation may touch: connectors and their level, programs, folders, network hosts and secret paths. The AI tool enforces them. See [Capabilities](../guides/capabilities.md).

**Case.** The unit an automation follows over time: a pull-request thread, a ticket. New events on an open case follow up on it. See [Cases and lifecycle](../guides/cases-and-lifecycle.md).

**Catch-up.** What a schedule does about ticks it missed while Hangar was off or asleep: `latest` (run once), `all` (run each, at most 10) or `skip`. See [Keep Hangar running](../operate/always-on.md).

**Command executor.** An automation that runs a program you wrote instead of an AI tool (`executor: { type: command }`). It is not sandboxed. See [Your first automation](../start/first-automation.md).

**Connector.** A service an automation may use, such as a mail account or GitHub, with access levels (for example `read` or `draft`) that say what each grants. Defined in `connectors.yaml`; they run on Claude Code. See [Connectors](../guides/connectors.md).

**Contract.** An action's limits on where a draft may go, such as the allowed targets. A draft that breaks it is refused whatever the policy. See [Actions and permissions](../guides/actions-and-permissions.md).

## D

**Draft.** An outward action an agent proposes, with its exact text. Nothing leaves until the permission says so. See [Drafts and approvals](../use/drafts-and-approvals.md).

## E

**Eval.** A saved test event for an automation, run on its real AI tool and compared with a baseline. What an eval drafts is never acted on. See [Testing automations](../guides/testing-automations.md).

**Event.** One thing an event source reports, such as a new mail or pull request. It opens a case, follows one up or closes one. See [Triggers](../guides/triggers.md).

**Event source.** The program that Hangar polls on an interval for events: it prints one JSON object per line, each with an `id`. See [Triggers](../guides/triggers.md).

**Executor.** Which tool carries out an automation: `claude`, `codex`, `antigravity` or `command`. Left out, the home's default AI tool is used. See [Choose an AI tool](../start/choose-ai-tool.md).

## F

**Finding.** Something a run reports about what it found, with rules (`on_finding`) that say what to do. A finding can be marked `injection: true` when outside text tried to steer the run. See [Findings and items](../guides/findings-and-items.md).

**Friction log.** A record, kept on your machine only, of how much effort Hangar asks of you: time, clicks and waits. It holds no text. Turn it off with `friction_log: false`. See [Security model](../operate/security-model.md).

## G

**Guideline.** A soft rule put into an automation's prompt, such as tone or naming. A guideline asks; a permission enforces. See [Guidelines](../guides/guidelines.md).

## H

**Health check.** A test Hangar runs before and between runs: the definition loads, programs exist, tools passed Verify safety, disk is free. A failing one blocks a run, and `hangar check` prints each. See [Health checks](../guides/health-checks.md).

**Hold.** What happens to an automation when a run trips a tripwire: nothing it triggers runs, and Run, Retry and Re-run are refused until you decide. See [Held runs](../use/held-runs.md).

**Home.** The folder that holds your definitions and Hangar's state (`~/Hangar` by default). See [Home folder](../operate/home-folder.md).

## I

**Inbox.** The one place where drafts waiting for you, required items and other things that need a decision are listed. See [Daily use](../use/daily-use.md).

**Input.** A value an automation asks for when you start it by hand (`inputs`), such as the pull request number. See [Triggers](../guides/triggers.md).

**Item.** A note you capture from anywhere (the menu bar app's shortcut, or `c` in the app). Hangar triages it with your AI tool. See [Daily use](../use/daily-use.md).

## K

**Knowledge pack.** Files an automation can look up: a git clone, a folder or a URL, indexed and refreshed on a schedule, with a trust level. See [Knowledge](../guides/knowledge.md).

## L

**Lifecycle.** What counts as one case for an automation and when it is done (`lifecycle`), or `single` when each run stands alone. See [Cases and lifecycle](../guides/cases-and-lifecycle.md).

**Loopback.** The address `127.0.0.1` (or `[::1]`), reachable only from the same computer. Hangar's app listens only there. See [Keep Hangar running](../operate/always-on.md).

## M

**Menu bar app.** A small macOS app, built on your Mac with `hangar app install`, that shows how many things wait, captures text with a shortcut and pauses Hangar. See [Menu bar app](../use/menu-bar-app.md).

## N

**Never.** The permission, `never`, under which an action is not offered to the agent and any draft for it is refused. See [Actions and permissions](../guides/actions-and-permissions.md).

## P

**Pause.** Stops schedules and event sources from firing, for one automation or for everything. Run by hand still works. See [Daily use](../use/daily-use.md).

**Permissions.** The per-action policy of an automation: `never`, `approve` or `auto`. See [Actions and permissions](../guides/actions-and-permissions.md).

**Profile.** Named values of yours (address, name, handles) kept in `profile.yaml`, used in definitions as `{{profile.<key>}}`. See [Profile](../guides/profile.md).

## Q

**Quiet hours.** A window, set per alert target (this computer or a chat), during which Hangar holds that target's alerts back. Drafts on a countdown also do not start in one. Critical alerts still go out unless you turned that off for the target. See [Notifications](../use/notifications.md).

## R

**Reads.** The `reads` setting in `hangar.yaml`: `open` (a run may read anything not denied) or `granted` (a run reads only its workspace, grants and linked knowledge). See [Security model](../operate/security-model.md).

**Required item.** An item Hangar raises that needs you, such as a failed run to investigate or a config file set aside. See [Findings and items](../guides/findings-and-items.md).

**Run.** One go of an automation: its prompt, transcript, workspace, result and drafts are kept under `runs/<id>/`. See [Concepts](../start/concepts.md).

**Runbook.** A longer instructions file for an automation (`runbook.md`), read with its steps. See [First automation](../start/first-automation.md).

## S

**Schedule.** A trigger that fires at times given as a cron expression, in your local time. See [Triggers](../guides/triggers.md).

**Send unless you stop it** (`send_after`). For an action you trust: a draft goes out after a delay unless you stop it first. See [Drafts and approvals](../use/drafts-and-approvals.md).

**Session.** A browser's right to use the app, made by `hangar open`. It lasts until it is unused for 30 days or you sign out everywhere. See [Security model](../operate/security-model.md).

**Shadow.** A mode for a new automation: its `auto` drafts wait for you until a set number of its runs were approved as written. See [Testing automations](../guides/testing-automations.md).

**Skill.** A `SKILL.md` that teaches an agent one task, such as checking a pull request. Global, or local to one automation. See [Skills](../guides/skills.md).

**Step.** One instruction in an automation's `steps`, followed in order. A run reports how each went. See [First automation](../start/first-automation.md).

## T

**Tick.** One pass of Hangar's scheduler, every `tick_secs` (15 seconds by default). It fires due schedules and polls event sources. See [Keep Hangar running](../operate/always-on.md).

**Tool.** A program an automation's run may start (`capabilities.tools`). A tool can be limited to subcommands, or run by Hangar so the run never holds your login. See [Capabilities](../guides/capabilities.md).

**Trigger.** What starts an automation: `manual`, `schedule` or `event`. See [Triggers](../guides/triggers.md).

**Tripwire.** A sign, judged from a run's own calls and drafts, that outside text may have steered it. It holds the automation or flags the case. See [Security model](../operate/security-model.md).

## U

**Undo window.** The seconds between pressing Send on a draft of an agent action and the write itself (`undo_secs`, 60 by default), when Undo still works. See [Drafts and approvals](../use/drafts-and-approvals.md).

## V

**Verify safety.** A check, run once per installed version of an AI tool, that its sandbox holds: writes, network, secrets and the environment. A tool runs nothing until it passes. Use `hangar verify`. See [Security model](../operate/security-model.md).

## W

**Workspace.** The one folder a run may write by default. It moves to `runs/<id>/workspace` when the run ends. See [Security model](../operate/security-model.md).

## Next steps

- [Concepts](../start/concepts.md): how the pieces fit together.
- [Definitions reference](../definitions.md): every field of every file.
- [Command line reference](cli.md) and [Environment variables](environment.md).
