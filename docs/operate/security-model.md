# Security model

What Hangar promises, and the mechanism behind each promise. It is for anyone deciding whether to let AI-agent automations run on their own computer, and for people who want to check the claims.

Hangar's two core promises:

- **A run can only do what its automation declares.** Each AI tool runs inside its own sandbox, built from the automation's [capabilities](../guides/capabilities.md).
- **Nothing goes outward without a decision.** Agents propose drafts. You approve them, or you set a per-action policy that says otherwise.

To report a problem, see [Report a vulnerability](#report-a-vulnerability).

## Local first

Your definitions are plain files in a folder you own (`~/Hangar` by default). Run records live in one SQLite file in `state/`. Hangar uploads nothing. The AI tool you chose talks to its own provider, as it does when you use it directly. Hangar's friction log, which records how much effort Hangar asks of you (never any text), stays on your machine and exports only to a local file.

## The app answers only a browser you opened

Hangar listens on loopback only (`127.0.0.1`). `hangar serve` refuses any other address. But on a computer, other programs and web pages can also reach loopback, so Hangar checks more.

| Check | What it stops |
|---|---|
| Only `localhost`, `127.0.0.1` and `[::1]` are accepted as the `Host`. | A web page that points its own name at your computer (DNS rebinding). |
| Every request that changes something carries `X-Hangar: 1`. Browsers cannot add that header to a cross-site request without a preflight, which Hangar never answers. | Another site posting to the app from your browser. |
| Changing requests must come from the app's own origin (`Origin`, `Sec-Fetch-Site`). | The same, from a second angle. |
| Every `/api` request except a version query and the sign-in route carries `X-Hangar-Token`, a token only a browser opened with `hangar open` holds. | A program that reaches loopback but has no session, such as a sandboxed run. |
| Responses forbid framing (`X-Frame-Options: DENY`), content sniffing (`nosniff`) and referrers (`no-referrer`). A content security policy lets only the app's own scripts run. API responses say `Cache-Control: no-store`. | Clickjacking, and a `javascript:` link an agent slipped into its output. |

**Sign-in.** `hangar open` writes a one-time code to `state/auth-code` and opens the app with the code in the URL fragment, which a browser never sends to a server. The code is good for 30 seconds and works once. The page trades it for a random token and keeps the token in its own origin's storage. Hangar stores only a SHA-256 hash of the token. A session unused for 30 days ends; **Settings → Sessions** lists them, and **Sign out everywhere** (or `hangar open --rotate`) ends all of them.

**No cookies.** A browser sends a cookie to every port of `127.0.0.1`, so another local server (a demo, or a dev server a run started) would receive it. Hangar uses a header instead.

**The menu bar app has a smaller key.** Its session can call three routes: its counts, a capture and the pause switch. It cannot read a draft, decide anything or open a browser session. See the [menu bar app](../use/menu-bar-app.md).

## Nothing goes outward without a decision

An agent never sends, posts or comments on its own. It proposes a **draft**: an outward action, with the exact text. Each automation's permissions say what happens next, per action:

| Policy | What happens to a draft |
|---|---|
| `never` | The action is not even offered to the agent, and a draft for it is refused. |
| `approve` | The draft waits in the Inbox for you. This is the default. |
| `auto` | Hangar carries it out on its own. |

```yaml
permissions:
  default: never          # only the actions named below are offered
  reply-to-thread: approve
```

Details that matter:

- A draft leaves `pending` exactly once, so it can never be sent twice.
- An action's contract (the places it may go) is checked when a run proposes a draft, when you decide, and again just before the action runs. A draft that breaks it is refused whatever the policy.
- Agent sends wait out an undo window, and you can undo until it ends.
- Hangar checks the delivery from its record: one call, no error.
- Every decision is in the audit log with the exact text. The log is hash-chained, so an edit in the middle of it can be detected.

See [Drafts and approvals](../use/drafts-and-approvals.md) and [Actions and permissions](../guides/actions-and-permissions.md). Writing `default: never` and naming each action is the least-privilege setting; Health warns when an automation leaves the default open.

## A run gets only its declared capabilities

An automation lists what it may touch in `capabilities`: connectors and their access level, programs, folders (`read` or `write`), network hosts, and secret paths. Hangar turns that into a tool-neutral plan, then into each tool's own controls.

| What | What Hangar asks the tool to enforce |
|---|---|
| Writes | The workspace and the write grants, through the tool's own sandbox and file rules |
| Network | Only the `network` hosts |
| Programs | Only the listed `tools` |
| Your own tool settings | None of them widen a run: they are ignored or refused |
| Cost | A dollar cap where the tool has one, and the timeout |

This is what Hangar asks each tool to enforce. It is not a claim about the tool itself, so Hangar checks it (below). An automation that needs something a tool cannot enforce runs only on a tool that can. Hangar refuses the run rather than start it with less confinement. The full table is in [AI tools](../definitions.md#ai-tools).

**Verify safety.** Before a tool runs anything, its installed version must pass a safety check: short calls in a scratch folder that try to write outside the run, read a canary in a denied folder, dump the environment, reach an unlisted host or reach Hangar's own API. Run it from the AI tools page or with `hangar verify <tool>` (about a cent per tool). A new version of the tool is checked again. `hangar verify` with no tool shows what each tool enforces now.

**What a run may read.** By default (`reads: open`) a run may read anything that is not on the deny list. With `reads: granted` in `hangar.yaml` it may read only its workspace, its grants, the knowledge it links and what its programs need to start.

**Run isolation.** Each run works in its own folder, which moves to `runs/<id>/workspace` when it ends. Other runs cannot read it, nor Hangar's `state/`. When a run ends, new or changed AI-tool config in its workspace (`.claude/`, `.mcp.json`, `AGENTS.md` and the like) is renamed to `<name>.quarantined`, never deleted, because a later session in that folder would load it. Anything a run left running is stopped before its workspace is settled.

## Prompt injection: tripwires and the hold

Automations read mail, pull requests and web pages, and a page can pretend to be instructions. Confinement limits what a steered run can do. Tripwires make sure you hear that it tried. Hangar judges them from what the run did (its tool calls and drafts), never from what the agent says about itself.

A run trips a wire when it, for example:

- reaches for Hangar's own records,
- tries a loopback address, where Hangar's API listens,
- tries an outward tool or command it was not granted and is refused,
- drafts to someone its action does not name, in an `auto` draft.

When one trips, the automation is **held**: nothing it triggers runs, Run, Retry and Re-run are refused, and `auto` drafts wait in the Inbox instead of going out. The case is flagged, and you get a required item and a notification. The run page shows each sign, the call that tripped it and the outside text the run read just before. **Not an attack** lifts the hold; **Keep held** changes nothing. See [Held runs](../use/held-runs.md) and [the hold](../definitions.md#possible-prompt-injection-the-hold).

## Secrets

- **Never readable.** Whatever its other grants, no run may read credential folders (`~/.ssh`, `~/.aws`, `~/.config/gh` and many more), the AI tools' own credentials, shell startup files, browser and keychain data, system temp folders, or Hangar's `state/`. A run that needs one names it in `capabilities.secrets`, and Health always warns about it. `secret_paths_extra` in `hangar.yaml` adds more.
- **Not inherited.** An AI tool starts from a cleared environment and gets only its own variables (see [Environment variables](../reference/environment.md)). A proxy address loses its user name and password.
- **Credentials stay with Hangar.** For programs that need your login, such as `gh`, an automation can list commands that Hangar runs for it (`run_by: hangar`). The run calls a fixed command with checked values and never holds the program or its token. Values that match a variable passed to such a program are replaced by `[secret]` in the output.
- **Knowledge skips secrets.** The index skips files named like secrets and never follows symlinks.
- **Export leaves them out.** `hangar export` never writes a secret, a run record, a draft or a profile value, and stops when it finds something that looks like one.

## Releases you can verify

`install.sh` does not just download a binary. It checks the file's SHA-256, then runs `gh attestation verify` offline against the bundle shipped with the release. The check requires that this exact file came from the Hangar repository's release workflow, for the release's tag, on GitHub's own runners. When the check fails, nothing is installed. Without the GitHub CLI the script stops, unless you set `HANGAR_ALLOW_UNVERIFIED=1` to accept a checksum-only install. See [Environment variables](../reference/environment.md).

## Report a vulnerability

Report it privately through GitHub: **Security → Report a vulnerability** on the Hangar repository. Do not open a public issue for it. Say what you found, how to reproduce it and which version you tested. Only the latest release and `main` get security fixes. The full policy is in [SECURITY.md](../../SECURITY.md).

## Next steps

- [Capabilities](../guides/capabilities.md): declare what an automation may touch.
- [Actions and permissions](../guides/actions-and-permissions.md): `never`, `approve` and `auto`.
- [Held runs](../use/held-runs.md): what to do when a tripwire holds an automation.
- [Keep Hangar running](always-on.md): why the app stays on loopback.
