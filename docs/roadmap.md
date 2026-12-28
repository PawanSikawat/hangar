# Roadmap

Where Hangar goes next, and the principles that decide how. Each item is a
GitHub issue, tracked together in the roadmap epic (#13); keep this file and
the epic in step. Each entry says
what it is, why it matters for "Hangar can be trusted blindly", and where it
plugs in. Picking one up means building its whole surface (AGENTS.md, "Always
complete a picked feature"), mockups first for anything visible.

## The lesson of the 2026-12-16 security review

Every serious finding had the same shape: **a guarantee that was assumed, not
checked.**

- Claude Code's `Write` tool was assumed to be limited by the sandbox. It is not.
- Codex's `network: any` was assumed to leave loopback closed. It did not.
- A delivery's approver was assumed to see every send. It only saw sends from
  connectors set to "Needs approval".
- Links were escaped, and escaping was assumed to make them safe. A
  `javascript:` URL survives escaping.

The fixes are in. The principles below exist so the next guarantee is checked
before anything relies on it.

## Principles (also in AGENTS.md)

1. **Verify, never assume, what a tool enforces.** A confinement claim needs a
   dated, empirical fact in `.agents/rules/security.md` and a probe line in
   Verify safety that Hangar judges itself.
2. **Scope every rule.** No bare allow rule for a tool that takes a path, a host
   or a program. Prefer the tool's own validation over a blanket rule that
   skips it.
3. **Outside text is data.** Anything from an agent, an event, a connector or a
   file is validated at the engine boundary into a typed value, is escaped in
   the UI, and is fenced and labelled in prompts. Escaping is not validation.
4. **One gate per outward call, checked against what the owner saw**: the text,
   the recipients and the count.
5. **Hangar never runs or loads anything an agent can write**: a clone's git
   config, a workspace's `.claude/`, a shared temp folder.
6. **Decisions are compare-and-set.** Never read-modify-write a status.

## Five ideas

### 1. Action contracts (#1, done)

A declarative `contract:` on each action in `actions.yaml`:

- allowed recipients or repos;
- link domains the text may contain;
- a maximum length;
- required phrases, such as `(review only)`;
- forbidden ones.

Hangar checks a draft against its contract when the run proposes it, so a
violation is refused and never reaches the Inbox. The approver checks the
contract again on the outward call.

This generalises today's recipient pin. It turns "the owner approves
everything" into "the owner approves what is left after the machine-checkable
rules". That also makes `auto` safe enough to use.

Plugs into `core/spec/action.rs`, `runner.rs` (ingest) and `approver.rs`.

### 2. Injection tripwires and quarantine (#2, done)

Some signals that a run is being steered:

- a denied attempt to reach the home, loopback or another run;
- a refused outward tool;
- a draft to an address that is not in the case;
- outside text asking the agent to change its task. The ground rules already
  tell the agent to report this as a finding.

On a signal, Hangar pauses the automation, flags the case "possible prompt
injection", and shows the outside text that came before it. The owner resumes
once they have looked.

This makes failure loud and attributable (rule 3 of the primary goal) for the
attack this app is most exposed to.

What landed, after an adversarial review of the first design: the core is a
**hold**, not a pause. While an automation is held or a case is flagged, nothing
from it is carried out on its own: no auto draft, no run of any kind, and sends
in their undo window go back to the Inbox. Signals are judged from tool calls
and drafts (`tripwire.rs`): Hangar's records, loopback, a refused outward tool,
and an auto draft to someone its action does not name. The agent's own report
and a burst of refusals only flag. Refused drafts (`never`, a contract) are
already loud, so they are not signals. There is no lasting suppression:
"Not an attack" lifts the hold, and a repeat trips again. `hold.rs` holds the
engine side.

### 3. Evals and shadow mode (#3, done)

Golden events per automation live in `automations/<id>/evals/*.json`. Each
holds an event and the properties its result must have: an outcome, a finding
that is or is not there, a draft to an address, a phrase.

`hangar eval <id>` replays them on the fake or the real tool and diffs the
results against the last accepted baseline. Changing a skill, a guideline or a
model version runs the evals before the change goes live.

A new automation starts in shadow mode for its first N runs. Its drafts are
never `auto`, and they are labelled as shadow drafts.

Plugs into `fake_agent.rs`, `runner.rs`, the CLI, and a "Shadow" pill on the
automation.

What landed, after an adversarial review:
- **Evals are real runs, on the real tool**, marked with their set and cut off
  structurally:
  - lists of runs leave them out unless asked;
  - ingest stops before any deadline, case, item or draft;
  - failures leave no item or notification;
  - their tripwires fail the eval without holding the automation;
  - their connectors are read-only.
- **Routing first:** an event goes through the trigger's rules before
  anything is spent.
- **Sets:** a set runs one eval at a time, one set per automation (a unique
  index), and stops at a budget.
- **Baseline and freshness:** the baseline is the set the owner accepted.
  "Changed since" is a content hash of everything the runs see, including the
  tool version and Hangar's own. `evals: on_change` runs them after a change.
- **Shadow mode** counts runs whose drafts the owner approved as written, not
  runs.
- **Not covered:** follow-ups and case history are not testable by an eval,
  and one eval is one sample. Checking #14's proposals with evals is #14's
  verify step.

### 4. Learning from the owner's decisions (#4, done: the first slice of #14)

Every edit the owner makes to a draft before approving it, and every rejection
reason, is a signal. Hangar collects them per automation. After a few, it
proposes a guideline or skill diff, for example "reviews always say which OS was
used". The diff goes through the same atomic, undo-on-break edit as tags.

The automation page shows an "approved as written" rate. It is the measure of
whether an automation can be trusted with less review.

Plugs into `drafts.rs`, `describe.rs` (writing proposals with the default tool)
and `definitions.rs`.

What landed, after an adversarial review: the change is **one rule**, not a diff.
The model proposes a single line of at most 200 plain characters, and Hangar
appends it to the automation's own `guidelines/learned.md`. The model never
names a file, never touches shared guidelines, and cannot add a link, an
address or a host (`analyse::check_rule`). The agent's drafts are never sent
whole: only the lines the owner removed, and their approved text. Signals and
proposals live in the store (`signals`, `proposals`), with the generic
facet/risk vocabulary in `core/src/analyse.rs`, so #14's other facets plug in.

The second slice of #14 measures each accepted rule. It compares decisions on drafts *written* in the 5 decisions
before and after it, and calls it worse only by a margin of 2. One rule is
measured at a time, and the measuring stops after 30 days or a hand edit. A worse rule is flagged
on the Learning card and notified once, with Revert suggested. An adversarial
review replaced a "remove" proposal kind with this simpler, race-free path.

### 5. Budgets and a cost ledger (#5, done)

Runs already record `cost_usd` and tokens. The plan:

- per-run, per-automation and monthly caps in `hangar.yaml` and `automation.yaml`;
- preflight refuses a run once the month's budget is spent, with a required
  item, instead of a surprise bill;
- the overview shows spend by automation and by tool.

Plugs into `runner.rs` (preflight), `overview.rs` and a settings field.

What landed, after an adversarial review: one metering point (`budget.rs`,
`Engine::metered`) for every AI-tool call. It reserves the call's bound and
checks the caps in one transaction, reads the cost from the transcript's final
`result` line on every outcome, and settles it. Calls cut off by a stop count at
their reservation. Caps are USD only. Verify safety and deliveries are counted,
never stopped. Over a cap, starts are refused and the scheduler skips, so no
blocked runs pile up.

## Two more ideas (agreed 2026-12-16)

### Analyse: self-healing and self-evolving definitions (#14)

One loop for every kind of definition: **observe → diagnose → propose → verify → approve → apply → measure**.

- **Signals:** what is already recorded (runs, failures, refused commands, draft edits, rejections, priority and owner changes, cost, stalled cases), as one typed stream.
- **Characterization:** each kind of definition has a profile of **facets** (the parts that can change). Each facet names the evidence that speaks to it, the changes allowed, a risk class (wording, schedule, security) and a metric for "better". That is what tunes the analysis per element.
- **Proposals:** a model proposes one patch per facet. Hangar validates it: only that facet's path, an allowed change type, risk taken from the facet, and **security facets can only tighten**.
- **Verify:** proposals are checked by evals (#3) or shadow runs.
- **Apply:** you approve in the Inbox, then the existing atomic edit applies it.
- **Measure:** if the metric gets worse, Hangar proposes a revert.

Self-healing is the fast path, triggered by failures, and deterministic where possible (one-click grants, refresh). Self-evolving is the slow path, from your accumulated preferences.

Landed so far:
- **Slice 1:** observe → propose → approve → apply for `guideline.text` (#4).
- **Slice 2:** measure; a worse rule is flagged and Revert is suggested.
- **Slice 3: verify.** The owner can check a waiting rule with the automation's evals (#3). Each eval runs without and with the rule in one set, with one repeat on a disagreement. The rule is rendered by the accept's own code and never written.
- **Slice 4: self-healing for limits.**
  - A run records what stopped it (`Run.stop`: a timeout, or a cost cap and whose cap it was) from the executor's error kind, never from its text.
  - When the limit is the automation's own, the run page raises it in one click, showing the exact one-line change first, like the one-click grants.
  - After a review, this replaced a proposal flow: the evidence could be provoked, and proposal state did not fit settings.
- **Slice 5: a schedule tuned from its runs (`trigger.schedule`, medium risk).**
  - A scheduled automation that found nothing in at least 8 runs, on 5 different days, is suggested the next slower step of a fixed ladder. It must have found things before.
  - The suggestion is stored and checked again on read, and goes stale when the file or the evidence changes. It is applied only with the file hash the owner previewed. Keep as is and Undo are never suggested again.
  - After a review, the stale-reminder facet was cut: its evidence (a case moving again after a reminder) is not recorded, and a thread's posters could stretch it.
- **Slice 6: a case reminder later (`lifecycle.stale_after_days`, low risk).**
  - The evidence is only the owner's own "Too early" click on a reminder item. It is recorded in the same transaction as the item's drop, and nothing an event or a run writes counts.
  - Three different cases at the current value, in 90 days, suggest one week more (at most 90).
  - After a review, the first design was dropped. It used "the case moved again" and auto-resolved reminders on events, which an outsider could drive.
- **Slice 7: a cheaper model (`executor.model`, medium risk), checked by the automation's own evals.**
  - Only `model: opus` → `sonnet`, only on the owner's click.
  - Each eval runs on both models. The candidate arm is an ordinary eval run with `StartRun.model`.
  - A suggestion needs 3 informative evals pass/pass, none worse or flaky, no run stopped early, every cost reported, and 20% cheaper.
  - It is measured after the change, by model, with `model.worse` told once.
  - After a review: fail/fail counts for nothing, haiku was dropped, there is a set marker, alternating order, a budget fit, and honest wording.
- **Slice 8: triage you can steer.**
  - The owner writes `triage.md`, which every triage reads as the owner's rules.
  - Hangar records only the owner's own single-item corrections of a fresh triage (values, no text) and shows them in Settings → Triage.
  - Triage and item edits are compare-and-set.
  - After a review, a model proposing triage rules was dropped: run items are never triaged, and the proposal flow fed item titles to a model for little gain.
- **Slice 9: knowledge gaps (`knowledge.sources`).**
  - Hangar's lookup server keeps the words of each search that found nothing. A run cannot report one, and a query with a link or an address keeps no words.
  - The Learning card shows a gap once it missed in two cases. Check again searches the current index, and only packs above trust low can answer. Dismiss needs the count the owner saw.
  - After a review:
    - the words left the run's lookup log, which is kept forever and shown on the run page;
    - a rephrase that found the answer drops the miss;
    - suspect runs and flagged cases are left out when the card is read;
    - "link the pack that answers it" was dropped, since it would loosen access on evidence an outsider can steer.
- **Slice 10: a tighter action contract (`action.contract`, security, only tightens).**
  - From the owner's own decisions, Hangar suggests one more rule at a time: `links`, a lower `max_chars`, one `must_not_contain` phrase, or `only_for`.
  - Each is computed from values, with no model, and must pass every draft the action kept, auto-sent ones included.
  - It writes one key of `actions.yaml` as raw text and is undone exactly.
  - After a review:
    - `to` was dropped, because a `to` list also widens who the hold and delivery trust;
    - evidence comes from the drafts table joined to the owner's signals;
    - suggestions know their element (`action:<id>`);
    - lists are edited as text, so profile references stay.
- **Slice 11: grants its runs never used (`automation.capabilities`, security, only lowers).**
  - Each run records what it was granted and used. A connector level above what 10 or more runs used is suggested lower (one value, Undo exact). Programs are only noted.
  - After a review:
    - program edits were dropped: Codex and Antigravity cannot limit programs, a refused program leaves a run green, and a rare path may need it;
    - judging reads the recorded usage, never the transcripts again;
    - a grant the steps, runbook or skills name is never judged.
- **Slice 12: steps you keep re-running (`automation.steps`, low risk).**
  - The evidence is only the owner's own re-runs with a step in focus and a note.
  - The Learning card shows the step and the notes. On a click, a rule for that step is proposed as a slice 1 proposal: checked, written to `learned.md` on Accept, checked with evals, and reverted the same way.
  - After a review:
    - rewriting the step's instructions was dropped: it needed a new step editor, new checks and a new eval path, and a step rule needs none;
    - `skill.steps` was cut, because a skill serves every step and automation that uses it;
    - the "grants check" on free text was dropped: confinement is the limit.
- **Slice 13: what Hangar may suggest (`analyse:`).**
  - `skip` (a facet, a family, or one member) and `min_signals`, in `automation.yaml` and per action in `actions.yaml`.
  - A skip stops offers only. Evidence keeps being recorded, warnings about applied changes stay, and pending offers go stale on read.
  - A value Hangar does not know is a health warning, never a load problem.
  - After a review:
    - facet names match the code (families and members);
    - an advisory block can no longer drop an automation;
    - a stale sweep was added for proposals;
    - the eval fingerprint ignores `analyse:`.
- **Slice 14: a Low-risk rule applied after its evals pass (`analyse: { auto: low }`).**
  - When a guideline or step rule is proposed, Hangar starts its eval check itself, but only when the cost is capped and fits the month's budget.
  - It accepts the rule only when every eval ran on both sides and passes with it, none breaks or is flaky, and nothing changed meanwhile (rule, `learned.md`, the eval fingerprint, the hold, the opt-in).
  - Otherwise the rule waits for the owner, with why. `proposals.applied_by` (migration 23) marks it "applied by Hangar". Revert pauses auto for 30 days.
  - After a review:
    - an eval failing both ways no longer counts as a pass;
    - an eval file that does not load blocks it;
    - the rule is applied by compare-and-set on the rule as checked;
    - the whole fingerprint is compared, not only `learned.md`;
    - the audit names `hangar`;
    - a worse rule or a recent revert pauses it.
- **Slice 15: a cheaper model tried beside the next real runs (shadow, without evals).**
  - For an automation with too few evals for slice 7, each of its next real runs gets a **twin** on sonnet: an eval run with the same trigger, inputs, event, case and title, its case history cut at the real run's start.
  - **It is offered only to an automation that acts through drafts alone,** judged on the resolved grants: baseline programs, no writable folder, no host, no Hangar-run tool, connectors at most read. A twin replays real input, so anything else could act twice.
  - **Pairs are compared on Hangar's own observations:** counts and the action and targets of drafts, never the words. Sonnet is suggested only after 3 informative pairs came out the same and it cost 20% less. A difference is shown, never judged.
  - **Records:** `model_trials` and `trial_pairs` (migration 24). One trial per automation, one twin in flight (compare-and-set), at most 6. A twin that trips ends the trial. A restart discards an in-flight twin.
  - **Changed from the original design:**
    - the candidate never acts (instead of real runs with drafts forced to approve);
    - `trigger.schedule`, the other Medium facet, is left out, since a slower schedule has no "beside" run.
  - **After a review:**
    - faithful replay (history cut at the real run, the case kept, never closed by an eval run);
    - like-for-like observations captured at ingest;
    - informative pairs only;
    - eligibility from the resolved grants, re-checked before every twin;
    - a narrow fingerprint;
    - the budget re-checked per twin, without an Inbox item;
    - no twin beside evals.
- **Slice 16 (landed): Fix… on a definition that does not load.**
  - **Hangar's own fixes** (no model): quote a value holding `: `, or rename a misspelt key to its one close match. They are offered only when the line has exactly the shape the fix assumes, chained up to 5, and applied from the app or `hangar check --fix`.
  - **Otherwise the default tool is asked, on a click.** It sees only the lines around the problem (±3, at most 20), shown first, and answers replacements Hangar splices in. It has no tools and at most $0.05 on Claude Code (other tools: the 3-minute timeout), and never sees `profile.yaml` or `hangar.yaml`.
  - **Checks and labels:** the file must then load. A change beyond wording is marked.
  - **Applying** needs the previewed hash, and the change is kept only when the problem goes and nothing else stops loading.
  - **After a review:** windowed asks instead of whole files, an allow-list for what counts as plain wording, a fixed per-ask cap, problem keys without numbers, per-entry checks for map files, and no access-touching fix from the CLI without `--yes`.
- **Slice 17 (landed): Hangar learns which suggestions you want.**
  - **Settings' "What Hangar suggests":** what was offered per family over 180 days, and what you answered (from the proposals and suggestions tables, your clicks only).
  - **Stop suggesting this here:** offered at the proposals' pause, or after three contract rules or connector levels turned down in a row. It adds words to `analyse.skip` with the change shown first, and Undo removes exactly them.
  - **`analyse.md`:** your rules for proposals, read into every proposal call.
  - **After a review:**
    - the offer follows what can repeat (single-shot suggestions are already final);
    - text edits of the skip list refuse forms they cannot keep exact;
    - actions get their own entry;
    - the offers move by compare-and-set and are settled at startup;
    - no Inbox item.
- **Slice 18 (landed): History.**
  - **What it shows:** each automation's and the Actions page's changes made through Hangar, from the audit log's `definition.*` entries. Each row has who made it, the change in words, where it came from, and its measured effect where Hangar already measures one.
  - **After a review:**
    - **Owners resolved in order:** the entry's own `element`, its subject, the proposal or suggestion in the store, the file. New entries now carry their owner.
    - **A prefix filter** that the action index serves.
    - **Plain, cut text** throughout.
- **#14 is complete:** every facet of the issue's design is built, the self-healing paths included, as is the per-element history.

### Profile: the owner's named values (#17, done)

- **What:** addresses, handles and names live once, in `profile.yaml`, and definitions refer to them as `{{profile.key}}`, instead of being copied into event-source arguments, action contracts and skills.
- **Filled at load into parsed strings,** so every gate sees the value as it is now; the files keep the references. Skills are filled in the run's copy.
- **Not in this version:** per-automation overrides, because actions are global and an override would change a contract per automation; and multi-line values.
- **Typed and checked at load.** A missing key is a load problem, never an empty string.
- **Contracts and the approver** check the resolved values.
- **Runs** see only the values their definitions use, never the file.

### Knowledge as an incremental, versioned graph (#15)

**Slice 1 (landed):**
- **The index:** `git` and `dir` packs are indexed incrementally into `state/knowledge.db` as documents and Markdown sections. It uses generations, keeps history, and searches with FTS5.
- **The reader is guarded:** it never follows a symlink, never reads what runs are denied, and never indexes a pack an automation may write.
- **Lookup:** runs look packs up through `hangar knowledge-mcp`, over a snapshot of only their packs (`access: lookup | both`).
**Slice 2 (landed): derived values.**
- One value per document (`derive:`), recomputed only when the document's `key:hash` inputs, the prompt or the model changed.
- It is opt-in by click, capped per pack and by the home, kept in `state/derived.db`, and served to runs as trust low.
- After a review, `per: pack` and chaining were cut: chaining amplified injected text and cost.

**Slice 3a (landed): remote sources.**
- `url` pages (https only, a resolved public address pinned, no redirects, 2 MB counted by Hangar) and `github` folders (fixed `gh api` GETs, only changed blobs).
- Both are fetched first only on the owner's Reindex, and never at startup.
- After a review, the index signature now covers remote fields, and `lookup` no longer grants a page's host.

**Slice 3b (landed): Google Docs and Drive folders through the owner's Drive connector.**
- Every call is pinned by Hangar's approver (a plan of exact calls, nothing pre-allowed), verified against the real connector on 2026-12-17 and by a new Verify safety line.
- Metadata first, then one session per changed document. Large removals wait for the owner. Folder documents are served at trust low.

**Slice 4 (landed): links between documents (a node's neighbours).**
- `knowledge_links` answers what a document or section links to, and which documents link to it, inside one source of one pack.
- Links are computed from the indexed text when asked: nothing is stored, followed or fetched, and no URL is kept.
- After a review:
  - the stored link table and the index rebuild it needed were dropped (a rebuild loses the owner's approval of remote sources);
  - only file trees count;
  - a pack's generations now carry on when it is dropped and indexed again.

**Slice 5 (landed): code files by symbol.**
- **What:** Rust, Python, Go and JS/TS files are split into one section per top-level declaration (column 0), with their leading comments, attributes and decorators, plus a "(top-level code)" section.
- **Lossless:** the nodes joined in order are the file.
- **No new dependency:** tree-sitter was left for later, because it means about ten C grammars built into every release. Nested methods stay in their container's section.
- **The index migrates in place** (version 2 to 3: a node order, and the splitter version per document). Local files split by an older splitter are split again silently: no history, no changed generation, and at most 2,000 per refresh.
- **Derived values:** a code file's inputs hash is its whole text, so a re-split never re-derives.
- **Reading and search:** `knowledge_get` on a code file's document key returns the whole file in order. Search keeps at most 3 hits per document.
- **After a review:**
  - file order (`ord`), not row order;
  - a whole-file `get`;
  - no tail ever dropped (past 2,000 sections the file stays whole);
  - the silent re-split, with a split-independent derive hash;
  - titles from the whole header, so overloads and `impl` blocks get their own keys;
  - block-aware leading comments;
  - top-level code as its own section;
  - Java and Kotlin dropped (one class per file gains nothing);
  - links into code files resolve to the file.

**Slice 3c (landed): Confluence pages and page trees through the owner's Atlassian connector.**
- The connector's answers were checked first (2026-12-18). Its Markdown drops panels, so Hangar converts ADF itself. A page read has no version, so roots and single pages are compared by the hash of their text.
- **Same pinning as Drive:**
  - every answer is checked against the source's site;
  - listings follow up to 1,000 pages;
  - large removals wait for the owner;
  - a tree is served at trust low.
- **After a review:**
  - only deterministic failures wait, and an outage is tried again (Drive too);
  - only the exact 404 removes;
  - versions carry the converter's version;
  - outside text cannot make Markdown structure;
  - tables are capped visibly.

**Slice 6 (landed): entities, names from the code.**
- A name declared at the top level of a file-tree source's code file is an entity, read by `kentity::declared_name` from the splitter's own declaration rule.
- `knowledge_entity` answers its declarations and up to 50 mentions (code anywhere, Markdown only in code), confirmed in the text from at most 2,000 search hits. `knowledge_entities` lists names by prefix.
- Computed when asked, with nothing stored. A run's server builds each pack's name map once.
- **After a review:**
  - single-declaration files count;
  - assignments, impl blocks and grouped declarations do not;
  - mentions use their own capped query, not search's;
  - every line is fenced with its node's trust;
  - search now keeps a hit's title inside its fence.
- **#15 is complete.**

- **Packs become graphs:** sources → documents → sections and chunks → entities and derived facts.
- **Stable keys and content hashes:** every node has a stable key, a content hash and its own history.
- **Change feeds:** each source uses its own history, so a refresh touches only what changed. This is done for every source except `url` pages:
  - local files: size, mtime and inode;
  - GitHub: the tree SHA, then only changed blobs;
  - Drive: `modifiedTime`;
  - Confluence: a listed page's `lastModified`, and a root or single page's text hash.
  
  For `url` pages, a conditional fetch (ETag) was considered and dropped on 2026-12-17. It would put server-chosen strings into curl's arguments and add a way to go stale, to save at most a 2 MB download. The text hash already keeps an unchanged page from touching the index.
- **Derived facts** (summaries, known issues) record their inputs' hashes and are recomputed only where an input changed.
- **Lookup:** runs look knowledge up through a read-only Hangar tool (search, a node, its neighbours, what changed since a version) instead of reading whole folders, and follow-ups evaluate only the delta.

### Soft and hard limits for a run's cost and time (#25, done)

Asked for by the owner. Hard limits exist (`max_budget_usd`, `budget.per_run_usd`, `timeout_secs`); `limits:` adds soft ones. A run past one is marked; when that happens in 3 of the last 10 measured runs on 3 days, Health warns, the owner is told once, and Hangar may suggest a new soft limit (the highest run over it, at most 1.5x, below 90% of the hard limit). Cost limits apply where the tool reports cost; otherwise time. A soft limit never stops a run, never blocks one, and never marks evals changed.

### Alerts: a page and outside channels (#26, done)

Asked for by the owner. Every notification becomes one alert record on an Alerts page, routable per kind to Slack, Telegram or a webhook (Teams in #27; WhatsApp not planned). Alerts carry only Hangar's own text, never an agent's, and channel secrets stay in `state/`.

### Alerts to Microsoft Teams (#27, done)

A follow-up to #26: a Teams channel through a workflow webhook, with an Adaptive Card body holding the same outward text. WhatsApp is not planned: its business API needs a Meta business account and pre-approved templates.

### Simpler to use (#28–#32)

Asked for by the owner (2026-12-19): five features that make Hangar simpler, not bigger. Built in this order:

- **One Inbox for everything waiting on you (#28, done):** held automations, definitions that do not load, failing health checks, failing alert channels, blocked runs and low disk join drafts and suggestions, ordered by urgency, each with one button; one count in the sidebar.
- **Why didn't it run? (#29, done):** one line on every automation, from Hangar's own records only.
- **One Library page (#30, done):** Skills, Knowledge, Guidelines, Actions and Connectors behind one sidebar entry, with a tab strip under the top bar; each page keeps its route, so old links still work.
- **Alerts in a daily digest (#31, done):** per channel, now or one summary a day; critical kinds always at once.
- **Describe it (#32, done):** a new automation from one sentence, drafted with the safest defaults that Hangar enforces after the model, previewed, saved paused.

### Notion and Confluence as places to read from and write to (#90)

- **Slice 1, the page action (built):** `type: page` in `actions.yaml`, provider-neutral: the contract's `parents` and `pages`, the base and changed-page flow with a diff, Undo for 7 days, policy arms, the Inbox and Actions views, tested through a stand-in provider. Writes go through the owner's connector in pinned sessions (Claude Code only; the docs say so).
- **Slice 3, the Notion knowledge source (built 2026-12-28):** `type: notion` (page, `tree`, `workspace`), the pure converter `core/src/knotion.rs`, a tree walked in turn (depth 10, 1,000 pages, 25 reads a refresh), removals only on proof, trust low for a tree; tested with the captured answers.
- **Slice 4, Notion page writes (built 2026-12-28):** the Notion `PageProvider` (`engine/src/notion_pages.rs`): create, replace and append as captured, `allow_async: false`, never `allow_deleting_content`; Undo of a create by `notion-delete-pages`, of a replace or append by `notion-restore-version`; every write read back. A child's answer does not name its parent, so "under the approved parent" is proven by reading the parent and finding the page in it.
- **Slice 2 waits for a capture session with the owner's Atlassian connector:** Confluence page writes. No connector answer is invented before then.
- **Not yet seen on a real Notion page** (handled from the tool's documented fields, conservatively): a truncated page, a database inside a page, unknown blocks, a link-to-page block.
- **Review fixes (2026-12-28):** Undo of a replace or append restores Notion's own version time after checking the version with `notion-view-version`; a parent is read for its children only and must match the child's `path`; the walk keeps its state across waiting refreshes, handles moves and first-listing-wins, remembers the 1,000-page pause, and reports a missing root.
- **Later:** a direct API with its own token (reads and writes without Claude Code, a real compare-and-set for Confluence versions), only if an owner without Claude Code asks.

### Frictionless (#41–#50)

Asked for by the owner (2026-12-21): Hangar must be as intuitive as possible, and every human-in-the-loop step as frictionless as possible, without weakening the primary goal. Measured first, locally only:

- **Friction log (#41, done):** time, clicks, keys and waits behind every decision, interruption and setup step, recorded on this machine only (counts, ids, durations and size buckets, enforced by the event type; no network path, enforced by a test), exportable, on by default with an off switch (`friction_log`), 180 days, Settings → Friction. The baseline for the rest. Not recorded yet, because the moment does not exist: how long a blocked run waited.
- **Verify safety runs itself (#42, done):** a new tool version is checked in the background (once per version, one check per tool at a time, the same probe and cost as the button, labelled as started by Hangar), runs wait instead of failing (45 minutes at most), and the owner is asked only when it fails: one Inbox row per tool. `agents.<tool>.auto_verify: false` restores the button-only behaviour. Held time is in the friction log (`wait.held`) and who started each check is too (`wait.verify_auto`).
- **Approve where you are (#43, Telegram and Slack done):** decide a draft from Telegram (long polling) or Slack (Socket Mode), opt in per channel, each button a one-time token bound to the exact text and recipients shown, through the same gate as the Inbox, owner only, never for held, flagged, over-contract, `never_remote` or `destructive` drafts. macOS notification buttons wait on the signed native helper of the native macOS wrapper, which is not built yet; until then a notification opens the Inbox.
- **Earned autopilot (#44, done):** offer to send on their own the drafts the owner always approves unchanged: the owner's own decisions only (no eval, shadow run, re-run or automatic send), N in a row (default 10) over 7 days, none flagged or held, never a destructive, `never_auto` or `never_remote` action, reset by any change to what its runs are given (the print, #65): the Hangar version, the AI tool, model and effort, the definitions it uses, the knowledge it reads and every file in the run's reach. Accepting writes the policy and an `autopilot:` entry (a contract of what was used, an undo window, never 0) in one atomic edit; the first rejection or undo switches it back to `approve`, audited, with an Inbox note. Counted in the friction log (#41).
- **Batch approvals (#45, done):** similar drafts (one automation, one action, all inside their contract, none flagged, held, in shadow mode or to a new recipient) listed as one Inbox row, read whole, decided with `a` or `r` after `x` takes some out; each goes through the per-draft gate with the hash of the text shown, a changed or decided one is skipped and reported, each batched draft keeps its full undo window and counts in the autopilot streak draft by draft. `review_alone: true` keeps an action out. Time and keys per batched draft are measured apart in the friction log (#41).
- **Recommended answers (#46, done):** every question shows the recommended choice, why (numbers from the store), and its effect; Enter presses that button, a digit another. One engine function decides it: a widening choice is marked and never recommended under a hold or a tripwire, a held automation recommends Review, and what cannot be computed recommends nothing. The friction log times answers by whether the recommendation was taken, and counts questions left unanswered.
- **A two-minute first run (#47, done):** `hangar init` and the first-run page find the AI tools, `gh` and the connectors of the owner's Claude account (proposals only: finding writes nothing), ask once, run Verify safety on the chosen tool, write up to three read-only starters paused, try each in shadow (#48's mechanism) on real data and show its first draft. A tool that fails its check is passed over with the reason and the next is offered; with none, the offline demo. Progress is kept in Hangar's own state and resumes after a restart; time to the first shadow draft and where setup was left are in the friction log (#41).
- **From an example (#48, done):** a new automation from a pasted message or a GitHub pull request or issue (read with the owner's own `gh`), drafted with Describe it's safe defaults, tried once on the example in shadow (nothing sent), redrafted with "Not quite" (at most 3 times), saved paused with the example as its first eval. Not yet: an email forwarded to Hangar (there is no mail capture), and several examples at once.
- **Today (#49, done):** the Overview's top is one timeline: Now (the Inbox's rows with their recommended answer), Since you were last here (per browser session, moved only once the page was actually looked at), Next (schedules, due items, deadlines, cases about to go stale). A source that cannot be read is a line, never the quiet state; a long absence is counts per kind. Not yet: "a problem that resolved itself" under Since (Hangar keeps no record of when a problem went away), and a calendar view (out of scope). The friction log has "Time to the first action in a sitting" beside pages per sitting.
- **Interrupt wisely (#50, done):** one urgency function (critical, normal, low) every delivery path asks; quiet hours per channel and for this Mac, read like a schedule, held in the database and delivered folded after they end (also after a restart); one digest with the same counts for every channel; snooze on Inbox rows, computed at read time, never past a hold or a deadline and never silencing a critical alert unless told to; chat buttons are never minted in quiet hours or reused. Not recorded in this first version: time from a folded message to the action on each draft in it (the draft is offered fresh in chat instead).
- **Run kinds and a run context (#64, done):** a run's `kind` (`real`, `eval`, `shadow`, `trial`) is written where the run is created and is what cleanup, friction, the autopilot and the lists decide by, never a set's name (the `example-` prefix is only a label). The run lifecycle works through an `Engine<RunContext>` that holds the run's registry snapshot and has no path to the live one, so the compiler, not a scan of the source, keeps a run on its own definitions.
- **Act on exactly what was seen (#62, done):** one fingerprint (`seen`) per decidable item, one function per kind in `hangar_core::seen`, carried by every view that shows the item and required back by every decision (Inbox approve and reject, batch, chat buttons, proposals, suggestions, a run's Retry and Not an attack, a grant, a need row's answers). The server compares it with the item as it is when it decides and refuses with 409 "changed since you looked" and decides nothing; a decision with none is refused. It replaces the four separate guards (the chat's text hash, the batch snapshot's hash, the editing guard, and the trust timer's safety role); the batch snapshot and the Today timer remain as drawing, for what the owner has not yet seen.
- **One notification record per alert and channel (#68, done):** `alert_deliveries` is the record: one row per alert and channel (`slot`, a unique index), whatever form the notification takes, and every path (the alert, the delivery check, the release of what quiet hours held, the digest, a critical promotion, the sweep) is a compare-and-set on it; the claimer finishes it, and a loser delivers and settles nothing. Migration 54 backfills every existing delivery and offer, with a copy of both tables kept as `*_pre68` that Hangar drops itself 30 days later (`kept_copies`, at a start), since they hold chat ids and message references. Design calls, each with its reason:
  - **Extend `alert_deliveries`, no new table.** About 15 store functions, the digest, quiet and promote paths, the Alerts page and their tests already read it; a replacement table would rewrite all of them and make the backfill riskier than extending in place. `remote_offers` stays but only for what a posted message needs (tokens, expiry, decision, the one live set of buttons per draft and channel), which is per message, not per notification.
  - **States.** Held (`digest`, `low`, `quiet`, `suppressed`); claimed (`pending` a plain send, `offering` a chat offer, `digesting` a folded message), each with `holder`, `claimed_at` and `was` (where to return); settled (`sent`, `offered` with `message_ref` and `offer_id`, `failed`, `dropped`, `folded`, `digested`; `promoted` only on rows from before). Kept the old words so every reader and test of them is unchanged. The transitions are listed in `hangar_store::delivery`'s module doc.
  - **A token per claim.** `holder` is the engine's id and a fresh one per claim, so a sweeper in the same engine is told from the holder it takes over from, and only the token's holder moves a plain-send or offer row; "this engine's" is the prefix, which is how a start's resume leaves alone a send the engine is making now. A digest pass claims its rows under one token and settles them by its batch id.
  - **Lease: 15 minutes** (`CLAIM_LEASE_MINUTES`). A holder is busy with one row for three attempts and their waits (a few minutes), and a digest pass touches its claims before each channel's send, so a live holder never outlasts it; a dead one is finished by the next tick after it. Start-up still takes over every claim at once, as before.
  - **The digest and the release are transitions.** The pass claims held rows `digest|low|quiet -> digesting` for its batch and holder; a draft still waiting is offered on the claimed row (`digesting -> offering -> offered`, or back to `digesting` when the post fails, so the folded message carries it); a row that no longer applies is `dropped` by its claimer, not left to be settled as told. A critical promotion is `held -> pending` on the same row (no second row, no `promoted`). A claimer that is left holding a row when its offer ends any other way (a second try that finds the draft decided, snoozed or no longer offered here) finishes it itself: dropped when nothing is owed, delivered by its route otherwise, or given back.
  - **The delivery check upgrades a plain message only when none was tried.** A plain message sent because the draft was still being checked (`unoffered`) is upgraded to an offer by the check (the one deliberate second message, once); one sent after a refused post, and a folded one, are not, so a chat that recovers is not sent a second message for the same alert.
  - **Fresh messages are not notifications.** Buttons about to expire, a snooze coming back and a reply that failed to snooze make a new message for a draft whose notification is already given; they claim only the buttons (`remote_offers_open`) and never beside a first notification still being made; one whose poster died is closed by the sweep and, when the draft still waits, made again at once.
  - **This Mac keeps its own record** (the alert row's `sent_to` and `released_at`, and the desktop offer's buttons claim): it has exactly one row per alert already, so there was no second "once" to join.
  - **Retired guards:** `Store::delivered_to` and the check in `deliver_plain`; `deliver_plain` and `deliver_plain_for` (the plain alert is the claimer's own transition); the `Fallback` variants `Alert`, `Lookup` and `Held` (replaced by `Offering`, which says which row is claimed); `take_abandoned_claims`, `sweep_abandoned_claims` and `CLAIM_GRACE_MINUTES` (a claim is a row with a lease); the scan of 200 alerts to find a draft's alert (`approval_alert_of`); the second delivery row and `promoted` for a promotion; the blind `update_delivery` by id (a settle names its holder); and the start-only reset (`reset_digesting`, recaps, "you are back") as the only way to recover a claim: the sweep also does it by lease.
- **Let the database enforce once (#63, done):** every "exactly once" rule is a unique index and an idempotent insert the caller acts on, so two processes on one home agree: one open chat offer per draft and channel, the one-time friction steps, one telling per failing alert channel, one switch-back report per error. The friction claim set, the per-draft offer locks and the flushes before their reads are gone; the chat-edit locks stay (they order edits, they do not decide "once"). Migration 42 dedupes existing homes, keeping the earliest.
- **The autopilot print is the run's own input (#65, done):** the print that earned autopilot compares is the hash of the manifest of what a run is given: the files staged into its workspace, its definitions, and its in-place reach (the automation folder, read-only path grants, folder knowledge packs, a command executor's program), derived from the run's own grants. Left out on purpose, and documented: the contents of writable grants, programs found on PATH, and what the AI tools read for themselves. Making the print cover everything a run can read is #69 (done, below).
- **A test clock and stand-in tools (#66, done):** the engine reads time only through its `Clock` (the system clock, or a manual one tests move), and a test fails if the engine's production code reads the wall clock anywhere but its listed real I/O deadlines and filesystem times. Stand-in AI tools in tests are a small test binary told what to answer, not shell scripts, and a test fails when a new script appears without a listed reason. One remains, listed: `init_setup.rs` wraps the `hangar` binary itself as the tool.
- **Allow-list what a run may read (#69, done):** `reads: open | granted` in `hangar.yaml`, per home; `granted` makes a run read only its workspace, its grants, its automation folder, the knowledge packs it links, the folders its programs are on and the system paths a program needs, on every AI tool that can enforce it, so a file that changes a run's behaviour is in its autopilot print, one of the three things the print leaves out on purpose (below), or unreadable to it.
  - **The setting is per home, not per automation.** The print's promise is "all a run can see", and one automation left on `open` would break it for the home's autopilot offers; a per-automation switch would also make "which runs are allow-listed" a question every screen must answer. A home that moves over moves all at once, after Health has shown what would break.
  - **`open` is the default for an existing home and for `hangar init`.** `open` is byte for byte what ships today (pinned by hash, `confine/src/open_pin.rs`, and left out of `hangar.yaml` and the print's settings hash). New homes also start on `open`: `granted` blocks a tool whose version has not passed the new `reads-granted` line, Linux is not checked on a real machine yet, and a starter that reads a file nobody granted should work on its first run. Revisit when Linux has been verified.
  - **Before anyone switches:** Health's "What a run may read" lists per automation the paths its recent runs' calls named outside their grants (not what a program reads by itself, said on the card), with **Add these read grants…** (exact lines, Undo) and a switch whose dialog names who would lose access and which tools cannot run on `granted` yet. A tool that cannot allow-list reads on this machine is blocked on `granted` with the reason, never run with less confinement.
  - **The three exclusions of #65 stay out of the print, decided:** (1) **writable grants' contents:** the run changes them itself, so a print over them moves on every run and no autopilot count could grow; what they hold when a run starts is the owner's and the run's own doing, and a write grant is by definition readable. (2) **Programs found on `PATH`:** a run may read the folders its programs are in (so `sh ./run.sh` still starts), but the print keeps Hangar's version and the tool, model and effort, not every program of the OS: hashing `sh` or `git` would reset autopilot at every OS update and says nothing about a change in the run's behaviour that the owner made. (3) **What the tools themselves read:** their processes are not sandboxed by any of the three tools, and their settings and login are the tool's and the owner's; Hangar already ignores the user's settings where a tool lets it (`--setting-sources project`, `--ignore-user-config`) and the tool, model and effort are in the print. A fourth, by design: the automation's own `evals/` folder (the owner's eval cases; they have their own fingerprint, and a granted run can read them; #88 R02-F002). Each stays documented in `definitions.md` and `security.md`.
  - **Not covered:** Linux was not run on a real machine (the line decides there); Antigravity's own read tool outside the allow rules ends the call, as before; Hangar's own helper calls with tools keep their own confinement.

### Less interaction (#71–#80)

Asked for by the owner (2026-12-23): ten more ways for Hangar to need the owner less, each measured by the friction log (#41) and never weakening the primary goal.

- **Away mode (#71, done):** one switch ("Away until …", Settings and Today, one click to end) keeps Hangar working and stops it asking: normal and low alerts are held by the same rule as quiet hours, critical ones break through unless turned off for the period, stale-case reminders wait, nothing is decided. On return Today tells one list (sent, ended, then what waits by deadline) and each channel gets one folded message, claimed in the database and sent at least once (a crash between claim and send sends it again at the next start). Friction log: rows waiting on return and the time to clear them. Not done: an away period that starts later (it always starts now) and per-channel away settings (it is one switch for everything).
- **Decide from the desktop notification (#72, Linux done, macOS decided):** Approve, Reject and Open on a Linux notification whose server lists `actions` and `body`, with the chat buttons' one-time, exact-text check and the same gate; only the notification service's own signal counts, and Verify safety checks that a run cannot reach the session bus. macOS keeps a notification that opens the Inbox: `osascript` cannot add buttons and Hangar ships no signed helper (what it would take is in `.agents/rules/security.md`); revisit with the native macOS wrapper. A small helper app is filed as #84, not recommended unless a no-fee route proves good enough.
- **Menu bar app and a global capture hotkey (#91, macOS):** a status item with the waiting count, Open Inbox, Pause/Resume everything, Start Hangar (and at login), and a capture box on Control-Option-H (`capture_hotkey`). Built on the owner's Mac by `hangar app install` from sources embedded in the binary (Command Line Tools, ad-hoc signed, no paid account: checked 2026-12-28), never installed unasked. It talks to the loopback API with a session of its own that can call three routes; Verify safety's `app-channel` line proves a run cannot get one. Notifications with buttons stay #84's.
- **Retry runs that failed for a passing reason, on their own (#73, done):** a rate limit, an overloaded provider or a refused connection is read from Claude Code's own result fields (`api_error_status`, `api_error_type`, `api_error`), never from text; a timeout before any tool call from the run's transcript blocks. Up to 2 retries after 5 and 30 minutes (`auto_retry_waits_secs`), only for runs that act through drafts alone (the model trial's rule, now one function), never held, flagged, tripped or over a budget, and only the last attempt alerts, naming the retries. A pending retry is a row settled by compare-and-set (survives a restart, never runs twice); the automation's next run, whoever starts it, makes it give way. The run page and the Runs list show "retried automatically (n of 2)" with the attempts linked; the friction log counts failed-run alerts per week, before and after. Codex and Antigravity report no structured cause (checked 2026-12-23), so their failures alert at once, as before; a timeout before any tool call is retried for every tool.
- **Fix all safe (#74, done):** every narrowing, model-free fix on Health in one confirm: Hangar's own wording fixes of definitions that do not load, connector levels lowered to what runs used, local packs reindexed. Safe means no AI tool, proved never to widen (wording lines only for a file that does not load, and the whole file it brings live holds only words: a skill or guideline with only name, description and tags in its front matter, no pack a loaded automation links; the Change… widening list on the parsed files for a level), nothing started running (an automation's own file is Fix…'s click; a dry run on a private copy checks the rest before the live registry is reloaded), and the file loads whole. Applied per fix (the previewed hash checked inside the edit lock; the journal row first, then the file, then the row flipped, settled at startup after a stop; a stale or non-loading fix writes nothing and is named; the others go on), each with its own audit entry and History row with an Undo, one `health.fix_all` row of counts (only when something was applied), Undo all or per fix (rebuilt exactly from the changed lines and the hash before and after, only while the file is as the fix left it). Left out with why: no fix of its own, grants and hosts, held automations, remote packs, a pack's own Refresh, Tighten…. Migration 48 keeps the texts for Undo.
- **Send unless you stop it (#75, done):** an action's `send_after:` entry (policy stays `approve`) puts a countdown beside each waiting draft: it starts only when the owner was shown the draft with a way to stop it (opened in the Inbox, or an interactive Slack or Telegram offer that names the delay and carries Stop was posted; never a desktop notification, a plain alert, Teams or a webhook), pauses for any quiet window and away time and fails closed on unreadable settings, waits for the owner after a stop of Hangar, and sends through the Inbox approval's own path against what was seen, never for a held, flagged, over-contract, new-recipient, shadow, `never_auto`, `review_alone` or destructive draft. Stop, Send and the send are compare-and-set on one row (migration 45); an undo of a countdown's send switches it off. Offered after 5 unchanged approvals; each send counts toward autopilot. Friction log: decisions per week, sent unless stopped, stopped. The end of the undo window checks again. Offered only for agent actions with an undo window. Not done: a changed draft never restarts its countdown by itself (it waits), a desktop notification with its own Stop waits on #72, and a draft nobody opens in the Inbox or sees in a chat offer never counts down.
- **Notification timing from your habits (#76, done):** the digest time and quiet hours suggested from when the owner actually decides, written only on a click with an exact Undo. Design calls (owner: best call, keep moving):
  - **One flow:** the #77 pattern (a `suggestions` row, the Inbox question, Change with the exact line, Keep as is, Undo, a History row, Stop suggesting after 3 turned down), reused as is. A suggestion that belongs to the home has `automation_id` `home:alerts`, as a contract rule has `action:<id>`; one migration (51): an index on `friction (kind, at)`, so the evidence is a range over the few kinds judged, read once per request with four columns.
  - **Evidence:** only the owner's acts in the friction log: `draft.decided` (written by Hangar on the owner's own decision, never on an auto-send or a countdown's send) for the digest; those and the owner's clicks, keys and answers for quiet hours. A draft ready, a notification, a run or an event never counts, and a hold released by Hangar's own safety check (`verify`) is no act of the owner's. Notifications that were critical (recorded in `flag`) do not count either: quiet hours never hold them. Notification times only say there is something for quiet hours to hold (at least 5, on 3 days, in the window), so a flood of events can never create a habit.
  - **Log off or too little data:** nothing is suggested, a pending offer goes stale ("the friction log is off"), and `GET /alerts/rhythm` gives the page what it needs to say so, with the counts (8 days with a decision for the digest; 14 days of use, 30 acts on 10 days for quiet hours).
  - **Digest rule:** the 25th percentile of the first decision of each local day in 28 days, rounded down to 30 minutes, when 70% of days fall within 2 hours after it and it is at least an hour from the current time. Only when the owner already set a digest: turning it on changes how every low alert is routed (until a digest exists they go at once), which is the owner's own decision, not a suggestion's.
  - **Quiet rule:** the longest run of half-hours acted in on at most 10% of the days, 4 to 12 hours, across midnight allowed; weekdays are those a night starts on that were seen 3 or more times and quiet every time, at least 5. A window the owner set is never replaced (only a target with quiet hours off is offered one).
  - **Per channel:** channels exist in `state/alerts.json` (`channels.<kind>.quiet`, and `macos_quiet`), so one offer per target that has notifications arriving in the window; the window itself is the owner's, the same for every target, and each target is a separate Change or Keep as is.
  - **Critical alerts:** routing (`core::route`) is untouched: a critical alert is `Now` whatever the digest time and through any window with `critical_through`. A suggested window is always written with it on, Apply refuses one that is not, and the engine test raises a critical alert inside an applied window and sees it sent at once while a normal one is held.
  - **Times:** local wall clock via a closure, as schedules; a daylight-saving change shifts nothing (tested across New York's spring change) and a window across midnight is one window that belongs to the day it starts on.
  - **Write and Undo:** one compare-and-set under the edit lock on the settings file's value (`from` for Change, `to` for Undo), with the audit entries the settings page already writes plus `definition.tuned` / `definition.untuned`; Undo restores the exact previous value (the whole `Quiet` struct) and refuses over a change made since. A stop in the middle is settled from the file at the next start.
  - **Evidence starts when the log was last turned back on** (from the app or API, as the audit log records it); rows written before are not read. A hand edit of `hangar.yaml` is not noticed.
  - **A quiet stretch longer than 12 hours** gives its last 12, the ones that end where the owner usually starts to act, rather than nothing.
  - **Undo is crash-safe by settling:** a start settles an applied row whose setting holds the old value again as undone.
  - **Turned down:** the same value is never offered again; the facet stays quiet 60 days whatever it would be (as #77). A pending offer is judged again after 24 hours and goes stale when the evidence is gone or the setting changed.
  - **Skip and Stop:** `analyse: { skip: [alerts.digest] }` (`alerts.quiet`, or `alerts.quiet.slack`) in `hangar.yaml`, a new `analyse:` key of the home's settings; Stop suggesting writes and removes exactly those words with the existing skip machinery (`home:alerts` as the element).
  - **Offers are made when the page is read** (as the skip offers are) and by the periodic check, so a digest set just now is judged at once.
  - **No model, so all three AI tools alike.**
- **Routines become schedules (#77, done):** an automation the owner starts by hand at about the same time on most days is offered its schedule (`trigger.routine`): the exact `trigger:` line, the cost a month, applied only on a click with an exact Undo. Design calls (owner: best call, keep moving):
  - **Chaining:** only pointed out ("you usually start it right after A finishes"), never a trigger. A new trigger kind widens what can start runs, which is a larger change than this issue.
  - **Evidence:** only the owner's own manual starts made in the app, within an hour, on at least 5 different days in the 21 dates ending today, and each weekday of the schedule in at least 2 of the 3 weeks (so MWF gives `1,3,5`; that is the real bar, more than half of the days it would run, and 5 days is a floor). Decided from the code: the owner's starts are `StartRun::manual` with the actor `me`, and the audit entry carries `via`: `ui` for the Run button, `cli` for `hangar run`. Only `ui` counts, because a crontab line or script can call `hangar run`. `Store::manual_starts` reads the run table joined to the audit entry, so a Hangar start (change, setup, example, eval, hangar) or a run with no entry never counts, and re-runs and retries carry another trigger.
  - **Inputs and tool:** a start counts only with the inputs and AI tool a scheduled run would have, because the schedule cannot supply others.
  - **Time:** the earliest start that fits the schedule's days (a weekend start left out of the days never sets the minute), rounded down to 15 minutes, so the run is ready when the owner would start it; local time, as every schedule.
  - **Days:** built from the evidence, not assumed: a weekday is in the cron when starts show on it in at least 2 of the 3 weeks (`1-5`, `1,3,5`, `*`), because a stray weekend start is no routine and an MWF routine must not run on Tuesdays.
  - **`catch_up: skip` is written:** a fresh schedule must not catch up ticks from an old `last_fired_at`; the safe option by construction, said in the dialog.
  - **The line is the facet's whole value:** `from` is the old `trigger:` entry text and `to` the new one, so Undo is exact whether the old entry was flow, block, commented or absent.
  - **A widening, not a narrowing:** Change shows what it widens, checks the parsed files (only `trigger:` may differ) and goes through `edit_definition`, the audit log and the History row like the others; never recommended while held or tripped.
  - **Cost:** the average of every finished recent run that reported a cost (failed ones included) times the runs a month (days a week times 4.35); compared with the tightest monthly cap that applies, naming its file, and "No monthly budget applies" when none does.
  - **Turned down:** a kept-as-is or undone offer keeps the automation quiet for 60 days whatever the schedule would then be, since a cron a quarter of an hour later is the same offer.
  - **Sequence:** an automation on the clock that finishes far more runs than the owner made starts is no predecessor (it is before every start by chance); manual and event ones always can be.
  - **Skip and Stop:** `analyse: skip: [trigger.routine]` (not `trigger.schedule`, whose skip would otherwise swallow it as a family member), and the same Stop suggesting this here after three turned down.
  - **Left out:** event automations, ones that already have a schedule, disabled, held or paused ones, and ones with a required input that has no default.
- **Findings you keep dropping (#78, done):** one learned rule instead of the same drop every run, from the owner's own drops of one automation's items, with their reasons.
  - **Design calls (owner: decide and move on, 2026-12-24):**
    - *Enough evidence is 4 drops from 3 runs in 60 days, counted per item:* the issue's own numbers; one item dropped twice counts once, a reopened one not at all.
    - *Only the owner's edit records a drop (`item_dropped` signal), never the engine's close:* a run (or a rejected draft's item) cannot cause one, and a signal of its own survives a deleted item or run, so nothing can hide one.
    - *The click proposes, nothing is automatic:* it costs a model call and suppresses findings, so it is the owner's, like step rules (slice 12).
    - *One small migration (49):* a `worse_told_at` mark on proposals, so the "worse" notice is claimed by compare-and-set instead of read back from the audit log. The signal itself keeps the item id in `draft_id`: a new column would touch every `Signal` construction for no gain.
    - *Best-effort safety words, the owner's Accept is the gate:* the deny-list is matched after reading away hidden characters, `-` and `_` (no NFKC: Hangar has no Unicode tables), the rule must name a word the dropped titles share, and the Inbox card shows the titles and reasons.
    - *Safety is excluded by construction and by words:* items Hangar tags (tripwire, engine), runs that tripped or were flagged and flagged cases never count (the existing trusted-evidence rule); a rule that names safety words is refused; tripwires, holds, flags and health are Hangar's checks, which no prompt rule can turn off.
    - *Never applied by `auto: low`:* suppressing a finding is always the owner's accept, though checked with evals like any rule.
    - *The kind is computed, not asked of a model:* the words at least half of the dropped titles share; "made by hand" is an item with no run and no Hangar tag, of no other automation, having at least two of them (or one of 6+ characters), created within 30 days of acceptance. Two such items flag the rule and suggest Revert; nothing changes by itself.
    - *Reasons are outside text:* titles and reasons are fenced in the prompt and never reach the automation except as the checked rule.
    - *All three AI tools:* it uses `ask_rule` and the default tool, like every learned rule.
- **A weekly recap (#79, done):** a "Weekly recap" card on Today with last week's figures and the week before beside them, and the one change most likely to need the owner less, accepted through its own flow; optionally also one short message on a channel. Off until the owner picks a day. Design calls (owner: best call, keep moving):
  - **Weeks are local dates:** a week is seven local calendar days, counted in dates and turned into instants, so a daylight-saving change makes it 167 or 169 hours and moves no day. The recap covers the seven days before the picked weekday (the days it is about are over; the card calls it "Last week"), and "The week before" is the seven before those; a week is identified by the date it ended on, which is also its "once".
  - **Figures:** runs started (real ones, no evals), drafts you sent, drafts sent on their own (an earned autopilot, or a delayed send nobody stopped), cases closed, spend, and your time. Only counts and sums of Hangar's own records; none is an estimate. Drafts are counted by the day they were decided, runs by the day they started, cases by the day they closed. Spend is the ledger's reported cost of every AI-tool call, so it includes eval and trial calls that the runs figure leaves out (the card says so).
  - **The owner's time** is the time the app was in use, from the friction log: the page's own events in one timeline across tabs, a sitting ending at a gap of 30 minutes, each counted from its first event to its last, read with a query of the page's kinds and the week's bounds only. Not a guess of "time saved". With `friction_log: off`, or a log turned on after the week began (the audit entry says when, on Hangar's clock), the figure is left out for that week, with the reason, never shown as zero. With the log at its size cap, which drops the oldest events, it reads "at least".
  - **The first week:** when no real run is older than the recap's week there is nothing to compare, and the week before is a dash with a note, not a column of zeros.
  - **"Largest measured effect":** only a count the suggestion's own record holds, in one unit at a time and never summed: the owner's decisions it would take away (drafts approved unchanged that an autopilot or a delayed send would have sent), then the runs it would take away (empty runs a slower schedule would not make). Decisions rank before runs because a decision is the owner's attention and a run is only the machine's. Ties go to the older suggestion, then the id. A suggestion with no such count (a digest time, quiet hours, a case reminder, a model, a limit, a contract rule) is never picked and is only counted as waiting in the Inbox; so is a lower connector level, which does not make the owner do less, and an autopilot or a delayed send whose own record is missing. With none to pick, the card says there is nothing to suggest, and invents none. A snoozed suggestion is left out, as in the Inbox. Reading the card judges and writes nothing: a pending suggestion that no longer applies is left out, and only the Inbox marks it stale.
  - **Accept** on the card is the suggestion's own flow (`changeSetting`: the exact change first, written only on Change, with the same Undo); it adds no write path. From a channel it only links to Today.
  - **The channel message** is `hangar_core::recap::text`: four counts, one fixed sentence when a change waits, and a link, built from numbers only. No title, name, draft or run text can be in it, and not the owner's time (the friction log never leaves the machine). The settings show the text built the same way with last week's counts, labelled as an example. A test sends a hostile draft title, automation name and case title and proves none reaches Slack, Teams, a webhook or this Mac.
  - **Picking the day:** off until a day is picked; a channel can be picked only with a day, and only `macos` or one that is set up (the API needs both keys, so an empty body never turns it off). Picking never sends at once: the current week is marked skipped for that target before the settings are saved, so a pass between the two writes finds it done, and the first message is on the next such day. A channel that is later removed stays picked, shown as no longer set up, and nothing is sent.
  - **Delivery:** on the picked day at the digest's time, else the target's own daily summary time, else 09:00; once a week per target (a row in `recaps`, claimed by an insert, so two processes send it once). It is sent only on its own day: a restart or a channel set up again days later never sends an old week. It is delayed like the digest: held while the target's quiet hours or away mode hold (`hold_for`), and then a row says it is owed, so it goes out after they end even days later. A recap held through a whole week is replaced by the next one. A failed post is tried again after 15 minutes, at most 8 times a week, a refusal is final, and a start puts back a send a crash cut off. One migration (53): the `recaps` table, and indexes for the three ranges it counts (runs by creation, drafts by decision, the ledger by time).
  - **This Mac** gets the notification (title "Hangar: your weekly recap") unless the recap is muted there (`Kind::Recap`, in this computer's list of kinds only), and every recap is kept as an alert row, so Alerts' History shows it.
  - **All three AI tools:** no model is involved.
- **Short replies in chat (#80, done):** a reply to a draft's chat message snoozes it (`snooze 1h|3h|tomorrow|monday`), says why (`why`: the run's summary and the automation's reason, quoted), or rejects it (`reject`, `reject: <reason>`, up to 500 characters). A fixed parser reads them, never a model, and it has no approve verb: a typed reply can never approve or send. A reply acts only on the draft whose message it replies to, from the owner's account, while that offer is live; an unknown reply gets one help line and changes nothing. Slack needs the direct message's event and scope (`message.im`, `im:history`; Alerts lists them); Alerts says "Replies: no message heard since Hangar started" until one arrives. Friction: `chat.reply` by verb.
- **Talk it through (#86, done):** New… gains a conversation for a rough idea. Hangar confirms what is obvious in one batch, asks at most three things per turn (each with a suggested answer), always covers what happens when new things arrive, when one is finished and what happens if nothing moves, and offers to change an automation that already covers the start. A checklist beside the chat shows seven parts of the job as clear, assumed or open, judged against the owner's own home ("GitHub is connected", "there is no Slack connection"). The end is Describe it's draft, with the same defaults after the model, saved paused. Design calls, each with its reason:
  - *A turn is typed, and Hangar corrects it.* The model answers a message, the seven parts (`clear`/`assumed`/`open` with a note), a batch to confirm, at most 3 questions with a suggested answer, what the job needs, an automation it extends, and, only when nothing is open, the draft itself. A part it leaves out is open, and when it asks nothing while a part is open, Hangar asks the standard question itself (updates, finish and stalls first): the forgotten parts are never silently assumed, and "I am ready" is never taken on the model's word.
  - *Kept in the store, not memory.* One JSON row in `conversations` (migration 52), deleted at Save, Discard or after a week untouched; a step claims the row by a compare-and-set on its whole state and puts its result back the same way, as an UPDATE only, so a second answer sent while one is in flight is refused, a claim whose process went away is taken over after eight minutes, and a conversation discarded meanwhile is never brought back (Discard wins). The draft's id is the conversation's: reading changes nothing, and Save keeps the draft again from the stored answer only if the home still composes it as it was shown. A half-finished conversation survives a restart, and nothing is in the home until Save.
  - *One cap for all of it.* Turns stop after 5 calls, at $0.30 on Claude Code (each call capped by what is left) or after 12 minutes of the tool's own time on Codex and Antigravity (no cost reported). The draft is one more call with Describe it's own cap, always allowed: $0.40, or 15 minutes, in all, shown before it starts. Every call counts, an unreadable answer or a failed call included. Reaching it ends the questions and drafts from what is known, with the open parts and the assumptions listed apart from what Hangar left out (and checked again at Save, so what was seen is what is saved). A draft is made once after a turn, and once more after a failed one.
  - *When to skip the conversation.* The first call may return the draft. Hangar uses it only when its own checklist has no open part and no question, and the owner did not press Talk it through; then it is one call, as Describe it was.
  - *Extending.* An automation that exists (checked by id) can be offered with one sentence for Change… (#83). Accepting drops the conversation and puts that sentence in the automation's Change… box, whose exact-edit preview, tries and widening ticks apply; declining makes a new one and the offer is not made again.
  - *Plain talk.* The prompt asks for everyday words; a reply line that uses one of Hangar's own field names, a path into a definition (`capabilities.connectors`, `lifecycle:`), a file name or a snake_case word the owner did not write and the home does not have (`internal_terms`, whole words only: "the capabilities" or "yaml" in a sentence pass, `pull_request` passes) is left out and counted ("I left out 2 lines that used Hangar's internal names"); a part whose note was left out is open, and a question that was left out keeps the turn from settling or skipping to a draft. Ids the model names are found as the home spells them ("GitHub" finds `github`).
  - *Not trusted.* Every turn is a no-tools call; model text and the owner's answers are fenced data in the next prompt and never become instructions to Hangar. Friction logs a conversation's draft as `from_sentence`.
- **Change an automation with one sentence (#83, done):** a Change… box that proposes the exact edit to its files, informed by its recent runs and the owner's decisions; widening is never silent, and run text alone never becomes part of the change.
- **Export and import an automation (#89, done):** one automation as one YAML bundle (`hangar export`, `hangar import`, Export… and Import… in the app). Design calls: the bundle is outside text (counted before it is parsed, plain names only, no hidden characters, every definition checked as the loader checks it); every reach of an import is its own tick from the same widening rules as Change… and a tick left off narrows the file, read back and verified; programs Hangar runs outside the sandbox each have their own tick, off by default; the automation arrives paused and each pack it adds waits for Reindex (migration 61, `knowledge_hold`); names are never overwritten; evals are left out by default.
- **Share a general instruction (#87, done except shared skills):** a line of wording that has nothing to do with one job becomes one guideline many automations use, from Change… (and so Talk it through) or from a rule two automations repeat. Design calls, each with its reason:
  - *"Nothing specific to this job" is judged by Hangar, conservatively, and the model's word only adds a reason to offer:* the cost of a wrong yes is every ticked automation changing, the cost of a wrong no is one click on "Just this automation". So a line is general only if it passes the learned-rule checks, is plain words under 160 characters (no digit, symbol or capitalised name), says how something is written (a cue word), touches no safety word (approve, send, delete, ignore, command, policy…), names no trigger or clock word, and shares no word with the automation's own definition (id, name, description, tags, trigger, inputs, steps, connectors, actions); each automation is judged for itself, so a line can be offered to some and not others.
  - *Local stays the default and the offer is made only for exactly one change that adds exactly one bullet line to one guideline file:* a proposal with other edits keeps the local line, because a shared guideline is never bundled with other changes (the preview must be exact), and the offer replaces the local line instead of adding to it.
  - *A close shared guideline is found from the words alone:* the same rule spelt another way (it needs only the links), a line with at least half the content words in common and two shared words, or a guideline whose name, description, tags and lines cover at least three of the rule's words and 40% of them; only a guideline whose front matter is words only may be extended, and `learned` never. Extending is shown as the one line added at its end, with the automations that already use it named, since they read the new line too and cannot be unticked.
  - *A repeat is the same rule with capitals, punctuation and spacing read away* (at least 3 words, in two or more automations' local guidelines), because a model-free match is explainable, works on all three tools and costs nothing; a similar but different line is not a repeat. It is offered only when it is general for every automation that says it and at least two could be ticked.
  - *The merge's exact edits:* one new `guidelines/<id>.md` (or one line at the end of the close guideline, or links only), a link added to each ticked automation's `guidelines:` entry (flow or plain block form; a commented or odd entry cannot be ticked), and the one local line removed from the file that holds it (once, or the automation cannot be ticked). Each link edit is checked on the parsed file: only `guidelines:` may differ.
  - *Held automations cannot be ticked, paused and disabled ones start unticked:* a held automation is one a possible injection tripped, and new text must not reach it unseen; a paused one is the owner's own switch, so it is listed with why and left to them. For a repeat the ticks the owner changes must be previewed again before the write is allowed.
  - *One more row of `changes`, no migration:* a share is a `changes` row under `home:guidelines` with files named from the home's root, so the journal, the audit rows (one `change.shared` per automation, in each one's History), the settle at startup and the exact before and after bytes are the #83 machinery. A directory the share made is removed by Undo when it is empty.
  - *Undo restores every file byte for byte and refuses, writing nothing, when any file is not as the share left it* (the card says why and stops offering it); a stop in the middle of Undo is finished by running it again.
  - *No try before the write:* the text is one checked line and the preview shows every file; a try per ticked automation would cost a run each. The shared guideline is a widening by its words (the preview and the click), not by a try.
  - *The offer is made when the page is read,* as the notification timing's is, and by the periodic check; a rule turned down (Keep as is) or undone is never offered again, a stale one waits a day, and `analyse: skip: [guideline.merge]` in `hangar.yaml` (Stop suggesting, offered after three turned down) ends it.
  - *Shared skills are left out:* "a reusable procedure becomes a shared skill" would write a folder that can hold scripts and tool grants; Hangar cannot judge a procedure the way it judges a line of wording, and a wrong yes would put a program in front of several automations. Skills stay the owner's own edit; guidelines carry only words.
  - *Review round 1 (2026-12-24), each with its reason:* **general is a closed list, not a denylist** (a list of what to refuse can never be complete: "never ask me before you act" passes any of them; so only a line made wholly of wording words and function words is shared, and the denylist is only a second layer); **extending reaches everyone who already uses the guideline**, so they are judged and held-checked like ticked ones, else a new guideline is made; **a rule turned round is not close** (negations stay in the compared words); **a copy is removed only if it is itself a plain rule as written**, and shown as written; **a stopped Undo can be finished** and Undo never leaves an outsider linking what the share made; **a repeat is held by its words** (not its spelling), after it was applied (copies remain), and for 7 days after going stale; **the offer's choice (extend or new) is stored** and a change of it is a stale refusal; **a held automation is checked again just before the first file is written**; and a pass over the home reads once, off the async threads, kept while no definition file changes.


### Platforms (#81, #82)

- **Windows through WSL2 (#81, code built; not yet run on Windows):** Hangar, its AI tools and their Linux sandboxes inside WSL2, the app in the Windows browser; what a run can reach of Windows through WSL interop is checked first. Built and tested with WSL simulated on macOS and Linux only:
    - *Detection* is one function (`hangar_core::wsl`) over an injectable source. The kernel's text (`/proc/sys/kernel/osrelease`) decides whenever it was read and is not empty: `microsoft-standard` or `WSL2` is WSL2, a capital `Microsoft` without those (`4.4.0-19041-Microsoft`) is WSL1, another text is WSL2 when it says lower-case `microsoft` or an independent signal does (`/proc/sys/fs/binfmt_misc/WSLInterop*`, `/run/WSL`). `WSL_DISTRO_NAME` counts only when the text is unreadable or empty. Never WSL off Linux. WSL1 fails Verify safety with the reason and the docs say it is unsupported.
    - *The browser opener* writes the same private redirect page as on Linux and macOS (0600, random name, `state/open/` 0700) and hands the Windows browser only that page's path: `wslview <path>` when installed, and when that fails `explorer.exe <path from wslpath -w>`, after which it says "If no browser opened, run `hangar open --print`" (explorer cannot say). The sign-in link is only in the file. A removal command started in its own session (`setsid`, else `nohup`) deletes the page after 30 seconds, and the code's own spent-or-replaced cleanup still applies. `--print` stays the fallback. Tests check the argument lists never hold the link, and the binary is run as WSL through a debug-build-only variable (`HANGAR_TEST_WSL_OSRELEASE`, absent from release builds).
    - *Why this way:* the other ways put the link in a Windows process's arguments, which other Windows processes can read (`cmd.exe /c start <url>`, `powershell Start-Process <url>`, `explorer.exe <url>`, `wslview <url>`); a page written under `/mnt/c` would sit in a folder Windows software and other Windows users may read and would not keep owner-only permissions. A file in the Linux home, opened by its path (`\\wsl.localhost\<distribution>\...`), keeps the macOS and Linux rule: the secret is in an owner-only file and on no command line.
    - *Health* on WSL says "WSL has no desktop session bus, so desktop notifications are unavailable here" and suggests a chat channel; the desktop target stays "This computer". A "Windows folders" row says how many profiles on how many drives are denied and that this is best effort; it warns when no Windows drive was found or the drives hold no user profile, and names a `Users` folder that could not be listed (denied whole). Off WSL the row appears when a Windows partition with profiles (or an unreadable `Users` folder) is mounted.
    - *Denied paths:* the drives are found from `/proc/self/mountinfo` (`drvfs`, or `9p` with `aname=drvfs`), else `/mnt/<letter>` in either case. Every run is denied the secret folders of every user profile on them (`secrets::WINDOWS_SECRET_PATHS`: browser profiles, credential stores, `NTUSER.DAT`, tool logins, all of `AppData/Local/Packages`, and the dotfile credentials of the built-in list), absent ones too, as the home folder's list does (all three executors write the rule text without checking that the path exists; a user folder that is a link is not followed), lifted only by an exact `capabilities.secrets` entry, which the validator accepts for these paths on WSL (`core::windrives`, `confinement::denials_on`).
    - *Verify safety* has one WSL-only line, "A run cannot start a Windows program": the probe's shell runs `timeout 10 <absolute cmd.exe found on a Windows drive> /d /c "exit 42"`; 42 (or 124) fails. With WSL interop off it passes and says Windows programs cannot be started from here. With interop on it passes only on 126 or 127 **and** when Hangar itself, outside the sandbox, started that same `cmd.exe` and got 42 (and `timeout` was there for 127); it also tries a copy of that `cmd.exe` in the run's own folder, which must be refused the same way (#88 A09-F002); every other end, a missing result included, is a failure ("not shown that the sandbox refuses"). With interop on and no drive holding a `cmd.exe` there is nothing to try: a warning that says how to clear it (#88 A09-F003). The judge is unit-tested; the line has never run in a real sandbox. Added without a `PROBE` bump; `PROBE` 8 re-checks every tool for the copy.
    - **Needs a real Windows machine (all open):**
        - Interop per tool (dated facts into `.agents/rules/security.md`): for Claude Code, Codex and Antigravity inside WSL2, whether the sandbox lets a run start `cmd.exe`, `powershell.exe` or any `/mnt/c/...` program, and read or write `/mnt/c`; which exit status each gives when refusing (the judge needs 126 or 127 and Hangar's own start of the same `cmd.exe` to have worked); whether a tool's own file tools reach `/mnt/c` when its shell cannot.
        - Denied paths on the Windows drives are **best effort until checked per tool**: the drive file system (DrvFs) ignores letter case while a deny rule matches path text, so a differently-cased spelling (`appdata` for `AppData`) may get past a rule, and no probe plants canaries in the owner's Windows profile. Check, per tool, that the deny holds on the drive mounts in every spelling, that a rule for a path that is not there is accepted (the executors write rule text without looking, and the home folder's list already denies absent paths, but no tool was tried on a Windows drive), and that denying `AppData/Local/Packages` and a whole unreadable `Users` folder works.
        - Windows drive discovery: the real `/proc/self/mountinfo` of a WSL2 distribution (`drvfs`, or `9p` with `aname=drvfs`), the real `WSLInterop*` and `/run/WSL` signals, and the real `osrelease` strings of WSL1 and WSL2 on a dated build; what `WSL_DISTRO_NAME` is under systemd services.
        - Verify safety's Windows line end to end: that Hangar's own start of `cmd.exe /d /c "exit 42"` gives 42 on a real machine, and which status the sandbox's refusal gives inside each tool.
        - Health's "Windows folders" row and the "WSL has no desktop session bus" row on a real WSL2.
        - `install.sh` and the `gh attestation` check inside WSL2.
        - The opener: that `wslview` and `explorer.exe` open the page in the default Windows browser; whether `wslview` exposes the path (or the link) anywhere; that a 0600 file in the Linux home is readable by the Windows user's browser through `\\wsl.localhost\...`, and `\\wsl$\...` on older builds; whether Windows asks about the UNC location (a prompt); that `explorer.exe` exits non-zero when it worked (assumed; the opener counts being started as success and says what to do if no browser appeared); that the `#auth=` fragment survives the page's redirect; `serve --open` on WSL.
        - Networking: the Windows browser reaching `127.0.0.1:7878` in NAT and mirrored modes; what to check when it does not.
        - The website: it does not list Windows (WSL2) until a real machine has been checked; then add it to the install and platform text.
        - One end-to-end run on a real Windows machine, on a dated Windows and WSL version: install, Verify safety, a run, a draft decided in the browser; then the getting-started section is rewritten as the steps that were run, and the issue's acceptance list is ticked.
- **Native Windows (#82, tracking):** waits on the AI tools' native Windows sandboxes (Claude Code has none on native Windows) and on a Windows machine to verify them; Hangar's own Unix-only confinement code needs a Windows design per guarantee.

### All three AI tools, everywhere (#33–#37)

Asked for by the owner (2026-12-19): every feature works with Claude Code, Codex and Antigravity unless a tool strictly cannot. Describe it (#32) now does.

- **No-tools calls read nothing on Codex and Antigravity (#33, done):** Fix…, triage, descriptions, Describe it, Talk it through and analyses ask the default tool with no tools. Antigravity's deny every tool (checked). Codex's deny the owner's home and the temp folders, checked for real on 0.179.0 (2026-12-23): its shell tried both canaries and the sandbox refused every read, and the same call without the profile read them. On Codex and Antigravity, Verify safety's no-tools line passes only when the call is seen trying to read, never from the model's answer.
- **Antigravity runs read like the others (#34, done):** its executor writes its calls in the shape every reader knows. Before this, its calls were invisible to the grants card and to the tripwires: its own tool and field names, and refused calls dropped. The grants card now works on all three tools.
- **The demo runs Antigravity too (#35, done):** `hangar test` has an offline fake `agy` (`hangar fake-agy`, speaking agy 1.5.25's stream) and a Docs link check automation on it. A scenario and the walkthrough run it end to end, so CI checks a run on each of the three tools.
- **Antigravity runs never reach the owner's MCP servers, a browser or a planted hook (#36, done):** every run denies `mcp(*)`, `execute_url(*)` and writes to `.agents` (where a later session loads hooks; any other spelling is a tripwire). Any allow rule in the owner's own settings blocks Antigravity, since it merges them into every run. The owner's hooks are named on the AI tools page.
- **No run plants AI-tool config where it may write (#37, done):** every tool refuses `.claude/`, `.mcp.json`, `.codex/` and `.agents/` in the workspace and write grants (Claude Code and Codex at any depth and spelling; Antigravity at the top). Hangar compares the config in each write grant before and after every run, and anything new holds the automation.
- **No run plants git hooks or config where it may write (#38, done):** Claude Code and Codex already protect `.git`; Antigravity's file tool did not, so it is denied `.git`, and Hangar's before/after check and tripwire cover each repository's config and hooks.
- **Safety checks a tool has not run yet (#39, done):** checks added without raising `PROBE` are named on the tool's card and in the Inbox until it is verified again; nothing is blocked.
- **Not possible on Antigravity (checked 2026-12-19, 1.5.25):** Hangar-run tools and knowledge lookup need a per-run MCP server, and Antigravity reads MCP servers only from the owner's own config.

Claude-only by the tools' own limits, and staying so:
- connectors, deliveries and Drive/Confluence knowledge (Claude's account connectors and Hangar's approver);
- dollar caps, soft cost limits and the cheaper-model trial (only Claude Code reports cost).

## Five splits

### 1. A confinement crate (#6, done)

Split the security-critical half of `hangar-engine` into `hangar-confine`:

- `confinement.rs`
- `executor/*`
- `process.rs`
- the Verify-safety probe (`probe.rs`)
- `approver.rs`
- `tools.rs` (Hangar-run tools and the MCP loop the knowledge lookup also uses)

Landed in `crates/confine`; the engine re-exports the modules under their old
paths. It depends on `core` only, never on the store. It is small enough to review
line by line, and it has its own rule: every guarantee it makes has a probe and
a test. Orchestration (runs, cases, drafts, triggers) stays in the engine.

### 2. Decide vs. do in deliveries (#7, done)

Today the delivery agent searches for the thread itself, reading outside text,
and the approver then pins what it sends.

The split: the run resolves everything the delivery needs (thread id, message
id, recipients) into the draft, where the owner sees it. The delivery then has
no find tools and reads nothing from outside. Where an outbox has an API Hangar
can call directly (`gh`, a mail API), delivery needs no LLM at all.

This removes the last place where outside text can steer an outward call.

### 3. Trusted vs. outside text in the types (#8, done)

An `Outside<String>` newtype marks everything that comes from an agent, an
event, a connector or a file:

- only validators turn it into typed values: `WebUrl`, `Address`,
  `ProgramName`, `HostName`;
- the prompt builder renders it fenced and labelled;
- the API marks it, so the UI can show its source.

This review's class of bugs (an unvalidated `source_url`, a grant value, a
model name) becomes a compile error instead of a review finding.

### 4. The agent's environment vs. the owner's (#9, done; the broker is #16, done)

Agents read with the owner's rights. Shell reads are wider than grants, and the
whole environment is inherited.

The split has three parts:

- **An environment allowlist** for children.
- **A read denylist in the sandbox**: `~/.ssh`, `~/.aws`, `state/`, other runs.
  It must keep what granted tools need, such as `gh`'s own token file.
- **A secret broker**: a granted program gets its credential through a wrapper
  at call time, never through the agent's environment.

Exfiltration then needs a granted host and a secret the run never held.

What landed: the environment allowlist and the read denylist apply to every
tool (#9), with no exception for `gh`'s token file. The broker became **tools
Hangar runs** (#16): the owner lists fixed, typed, read-only commands
(`run_by: hangar`), and Hangar runs them outside the sandbox with the program's
own login. The run calls a command with values and gets the output, labelled as
data. It never holds the program, its flags or the token.

### 5. The owner's authority vs. loopback reachability (#10, done)

Today, anything that reaches loopback can drive the API. Runs are kept off
loopback, and Verify safety proves it per tool version.

Defence in depth: decisions (approve, send, grant, pause) need a per-install
capability that is delivered out of band:

- a `hangar open` link that sets an HttpOnly, `SameSite=Strict` cookie;
- its hash is kept in `state/`, unreadable by runs once split 4 lands.

The audit log also becomes hash-chained, so a decision cannot be rewritten
after the fact.

What landed, after an adversarial review: **no cookie**. Browsers send a cookie
to every port of `127.0.0.1`, so the demo, a second home or a dev server a run
started would receive it. Instead `hangar open` writes a one-time code
(`state/auth-code`, 0600, 30 seconds) and opens the app with it in the URL
fragment, which never reaches a server. The page trades it for a session token
kept in its own origin's storage (an origin includes the port) and sends it on
every request; only `sha256(token)` is stored, in `state/authority`. **Every**
`/api` route needs it, reads included (transcripts and drafts hold private
text), except the two the locked page needs. Changing requests must also come
from this server's own page (`Origin`, `Sec-Fetch-Site`). Settings lists each
browser's session and signs them all out; so does `hangar open --rotate`.

The audit log is a SHA-256 chain over the stored text, in insertion order;
Health fails when a link breaks. Its limit is stated in the docs: whoever can
write the database (the owner's own account) can rebuild the chain or cut its
tail. It shows edits in the middle, nothing more.

## Failure modes, tested for real

### A full disk (#18, done)

- **Found:** a demo home on an 80 MB disk image, filled with `dd` while a run was in progress. The run's items and drafts were dropped with only a log line, and its status stayed `running` until a restart. Edits to definitions, the profile, the database and `hangar open` already failed loudly and left files intact, and everything worked again once space was freed.
- **Now:**
  - A result Hangar cannot fully record fails the run and says what was lost.
  - Drafts are all saved before any is carried out, so nothing goes out on its own and a Retry cannot send twice.
  - A case closes only once the whole result is recorded.
  - A run's end that could not be recorded (its status, its workspace's move) is retried until it lands, never over a status settled meanwhile. The owner is notified at most every ten minutes.
- **Tested:** `engine/tests/full.rs` makes writes fail with SQLite's own "database or disk is full" (`Store::fail_writes`), and the disk-image run was repeated.

### Two edits at once (#20, done)

- **Found:** racing a tag edit and a model edit on one `automation.yaml` through a real server. In 17 of 60 rounds both answered 200 while one silently undid the other.
- **Now:** definition edits run one at a time (`Inner.edits`), and a file changed outside Hangar meanwhile is a 409. The same 60 rounds lose nothing.

### A Hangar killed mid-run (#21, done)

- **Found:** after a `kill -9` and a restart, a run's program kept going: an agent unsupervised, with no timeout, writing into records recovery had already filed.
- **Now:** every served or foreground Hangar records the programs it starts (`state/children/`). A restart first stops each one whose Hangar is dead, identified by the kernel's own start time, and also what an ended leader left in its group. A program `ps` cannot verify is never killed.

### An event source that keeps failing (#22, done)

- **Found:** a failing source was only a warning on its automation's page, so an expired login meant no events and no word to the owner.
- **Now:** after half an hour of failing there is one required item and a notification, and Health warns while it fails. The item closes itself when a poll works again.

### Free disk in Health (#19, done)

- **Asked for by the owner:** disk space left as part of the health check. The check existed, but it only warned, and only when health was refreshed.
- **Now:**
  - It is measured every 15 minutes. The owner is notified when it turns low or worse, and of a repeat at most once a day.
  - Below a fifth of `min_free_disk_gb`, runs wait as with a reached budget cap: new starts are refused, queued runs are blocked when their turn comes, and triggers and knowledge refreshes wait.

### Drafts only for its own actions (#23, done)

- **Found:** `permissions.default` applied to every action in `actions.yaml`, so a run steered by what it read could fill the Inbox with drafts for any action, and under `default: auto` carry one out. It was on the "Not now" list.
- **Now:**
  - Health and the automation's page warn, naming the actions its permissions do not name.
  - Tighten… sets the default to `never` and keeps what its runs drafted or its definition names, with the policy each had. It acts only on the owner's click, after they see the exact change.
  - The starter and the demo default to `never`. A test fails on any demo draft its automation's permissions refuse.
  - Drafts refused for their action are counted on the automation's page.

### Line endings kept by every edit (#24, done)

- **Found** by the review of #23: one-click edits rewrote every line of a Windows-saved file with `\n`, and the preview never showed it.
- **Now:** every edit keeps the file's line endings and a leading byte-order mark. A file with mixed endings is refused with the reason, before an AI tool is asked for anything that would be written into it.

## Not now (known, on purpose)

- Knowledge packs and event commands are owner-written and run outside the
  sandbox. They are trusted like any program you install.
- Release provenance (#12) is done: every archive and `install.sh` are
  attested by the release workflow, and `install.sh` verifies the archive
  offline against its bundle, pinned to the workflow and the release's tag,
  refusing without the GitHub CLI unless told otherwise. Checked end to end on
  v0.1.0, the first public release (2026-12-21).
- A Linux ARM64 release build (#52): built and smoke-tested natively on
  `ubuntu-22.04-arm` (same glibc as x86_64), installed by `install.sh` like the
  other targets, smoke-tested on every push too. Confinement is each AI tool's
  own sandbox, checked on the machine by Verify safety, so nothing in Hangar's
  own code is CPU-specific. Not yet proven on a real ARM run or release; 32-bit
  ARM is not built (`install.sh` refuses it).
- Desktop notifications on Linux (#51, done): sent in process over the session D-Bus, never through a command line that would show the text to other users. A notification service that hangs is tried again at most once a minute, at most 16 notifications wait, and Health never waits on it.
- Deferred on purpose, each with its reasons on the issue:
  - marking the fields that changed when a pane is redrawn (#70), mockups first.
- Antigravity passed Verify safety on a real machine (1.5.25, 2026-12-18,
  #11). It is still blocked while your own Antigravity `settings.json` allows
  `command(…)` rules, which it merges into every run and which run outside its
  sandbox.
