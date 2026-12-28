//! Schema migrations, tracked with SQLite's `user_version`.
//!
//! Migrations are append-only: never edit a shipped one, add the next.

use rusqlite::Connection;

const MIGRATIONS: &[&str] = &[
    // 1: initial schema
    r#"
    CREATE TABLE cases (
        id            TEXT PRIMARY KEY,
        automation_id TEXT NOT NULL,
        key           TEXT NOT NULL,
        title         TEXT NOT NULL,
        url           TEXT,
        status        TEXT NOT NULL,
        created_at    TEXT NOT NULL,
        updated_at    TEXT NOT NULL,
        UNIQUE (automation_id, key)
    );

    CREATE TABLE runs (
        id            TEXT PRIMARY KEY,
        automation_id TEXT NOT NULL,
        case_id       TEXT REFERENCES cases(id) ON DELETE SET NULL,
        trigger       TEXT NOT NULL,
        title         TEXT NOT NULL,
        status        TEXT NOT NULL,
        closure       TEXT NOT NULL,
        summary       TEXT,
        error         TEXT,
        inputs        TEXT NOT NULL,
        event         TEXT,
        findings      TEXT NOT NULL,
        cost_usd      REAL,
        created_at    TEXT NOT NULL,
        started_at    TEXT,
        finished_at   TEXT
    );
    CREATE INDEX runs_by_automation ON runs (automation_id, created_at DESC);
    CREATE INDEX runs_by_status ON runs (status);
    CREATE INDEX runs_by_case ON runs (case_id);

    CREATE TABLE action_items (
        id            TEXT PRIMARY KEY,
        run_id        TEXT REFERENCES runs(id) ON DELETE SET NULL,
        case_id       TEXT REFERENCES cases(id) ON DELETE SET NULL,
        automation_id TEXT,
        title         TEXT NOT NULL,
        detail        TEXT NOT NULL,
        priority      TEXT NOT NULL,
        owner         TEXT NOT NULL,
        status        TEXT NOT NULL,
        tags          TEXT NOT NULL,
        due           TEXT,
        source_url    TEXT,
        how           TEXT,
        prompt        TEXT,
        blocked_on    TEXT,
        drop_reason   TEXT,
        triage        TEXT NOT NULL,
        created_at    TEXT NOT NULL,
        updated_at    TEXT NOT NULL,
        resolved_at   TEXT
    );
    CREATE INDEX items_by_run ON action_items (run_id);
    CREATE INDEX items_by_status ON action_items (status, priority);

    CREATE TABLE drafts (
        id            TEXT PRIMARY KEY,
        run_id        TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
        automation_id TEXT NOT NULL,
        action        TEXT NOT NULL,
        target        TEXT,
        subject       TEXT,
        body          TEXT NOT NULL,
        rationale     TEXT,
        policy        TEXT NOT NULL,
        status        TEXT NOT NULL,
        outcome       TEXT,
        created_at    TEXT NOT NULL,
        decided_at    TEXT
    );
    CREATE INDEX drafts_by_status ON drafts (status, created_at);

    CREATE TABLE audit (
        id      TEXT PRIMARY KEY,
        at      TEXT NOT NULL,
        actor   TEXT NOT NULL,
        action  TEXT NOT NULL,
        subject TEXT NOT NULL,
        detail  TEXT NOT NULL
    );
    CREATE INDEX audit_by_time ON audit (at DESC);
    CREATE INDEX audit_by_subject ON audit (subject);

    CREATE TABLE trigger_state (
        automation_id TEXT PRIMARY KEY,
        last_fired_at TEXT,
        last_polled_at TEXT,
        last_error    TEXT,
        paused        INTEGER NOT NULL DEFAULT 0
    );

    CREATE TABLE seen_events (
        automation_id TEXT NOT NULL,
        event_id      TEXT NOT NULL,
        seen_at       TEXT NOT NULL,
        PRIMARY KEY (automation_id, event_id)
    );

    CREATE TABLE knowledge_state (
        knowledge_id  TEXT PRIMARY KEY,
        refreshed_at  TEXT,
        last_attempt_at TEXT,
        error         TEXT
    );

    CREATE TABLE app_state (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    "#,
    // 2: which AI tool ran a run, with which model, and the tokens it used
    r#"
    ALTER TABLE runs ADD COLUMN agent TEXT;
    ALTER TABLE runs ADD COLUMN model TEXT;
    ALTER TABLE runs ADD COLUMN tokens INTEGER;
    "#,
    // 3: who closed a case, when and why
    r#"
    ALTER TABLE cases ADD COLUMN closed TEXT;
    "#,
    // 4: who wrote each definition's description, and for which content
    r#"
    CREATE TABLE descriptions (
        subject      TEXT PRIMARY KEY,
        source       TEXT NOT NULL,
        content_hash TEXT NOT NULL,
        written_at   TEXT NOT NULL,
        error        TEXT,
        attempted_at TEXT
    );
    "#,
    // 5: run step states, deadlines and context; what happened to each event;
    // knowledge versions
    r#"
    ALTER TABLE runs ADD COLUMN steps TEXT;
    ALTER TABLE runs ADD COLUMN deadline TEXT;
    ALTER TABLE runs ADD COLUMN context TEXT;
    ALTER TABLE cases ADD COLUMN deadline TEXT;
    ALTER TABLE seen_events ADD COLUMN outcome TEXT;
    ALTER TABLE seen_events ADD COLUMN title TEXT;
    ALTER TABLE seen_events ADD COLUMN case_id TEXT;
    ALTER TABLE seen_events ADD COLUMN run_id TEXT;
    ALTER TABLE seen_events ADD COLUMN event TEXT;
    ALTER TABLE knowledge_state ADD COLUMN version TEXT;
    ALTER TABLE knowledge_state ADD COLUMN versions TEXT;
    "#,
    // 6: the undo window of a draft being sent
    r#"
    ALTER TABLE drafts ADD COLUMN send_at TEXT;
    "#,
    // 7: a failed delivery that sent nothing can go back to the Inbox
    r#"
    ALTER TABLE drafts ADD COLUMN nothing_sent INTEGER NOT NULL DEFAULT 0;
    -- Earlier failures said so in words; "called N times" never did.
    UPDATE drafts SET nothing_sent = 1 WHERE status = 'failed' AND outcome LIKE '%Nothing was sent.%';
    "#,
    // 8: what the outbox changed in a sent text (JSON)
    r#"
    ALTER TABLE drafts ADD COLUMN changed TEXT;
    "#,
    // 9: where an agent action's message goes, and what Hangar read about it (JSON)
    r#"
    ALTER TABLE drafts ADD COLUMN delivery TEXT;
    "#,
    // 10: injection tripwires: the run an automation is held for, and a case's flag
    r#"
    ALTER TABLE trigger_state ADD COLUMN tripped_by TEXT;
    ALTER TABLE cases ADD COLUMN flag TEXT;
    "#,
    // 11: Analyse (#4, #14): evidence from the owner's decisions, and proposed changes
    r#"
    CREATE TABLE signals (
        id        TEXT PRIMARY KEY,
        element   TEXT NOT NULL,
        facet     TEXT NOT NULL,
        kind      TEXT NOT NULL,
        run_id    TEXT,
        draft_id  TEXT,
        before    TEXT,
        after     TEXT,
        detail    TEXT NOT NULL DEFAULT '',
        at        TEXT NOT NULL,
        used_by   TEXT
    );
    CREATE INDEX signals_element ON signals (element, at);
    CREATE TABLE proposals (
        id           TEXT PRIMARY KEY,
        element      TEXT NOT NULL,
        facet        TEXT NOT NULL,
        file         TEXT NOT NULL,
        rule         TEXT NOT NULL,
        rationale    TEXT NOT NULL DEFAULT '',
        expected     TEXT NOT NULL DEFAULT '',
        evidence     TEXT NOT NULL DEFAULT '[]',
        risk         TEXT NOT NULL,
        status       TEXT NOT NULL,
        reason       TEXT,
        created_at   TEXT NOT NULL,
        decided_at   TEXT,
        snooze_until TEXT
    );
    CREATE INDEX proposals_element ON proposals (element, created_at);
    "#,
    // 12: when a rule was accepted, so its effect can be measured (#14)
    r#"
    ALTER TABLE proposals ADD COLUMN accepted_at TEXT;
    "#,
    // 13: the spend ledger (#5): every AI-tool call, with past runs imported once
    r#"
    CREATE TABLE spend (
        id            TEXT PRIMARY KEY,
        at            TEXT NOT NULL,
        period        TEXT NOT NULL,
        kind          TEXT NOT NULL,
        automation_id TEXT,
        run_id        TEXT,
        tool          TEXT,
        status        TEXT NOT NULL,
        reserved      REAL NOT NULL DEFAULT 0,
        cost_usd      REAL,
        tokens        INTEGER
    );
    CREATE INDEX spend_period ON spend (period, automation_id);
    INSERT INTO spend (id, at, period, kind, automation_id, run_id, tool, status, reserved, cost_usd, tokens)
        SELECT 'import-' || id, created_at, substr(created_at, 1, 7), 'run', automation_id, id, agent,
               CASE WHEN cost_usd IS NULL AND tokens IS NULL THEN 'unknown' ELSE 'done' END, 0, cost_usd, tokens
        FROM runs WHERE status NOT IN ('queued', 'blocked') AND started_at IS NOT NULL;
    "#,
    // 14: a hash-chained audit log (#10); older rows are chained once at open
    r#"
    ALTER TABLE audit ADD COLUMN prev_hash TEXT;
    ALTER TABLE audit ADD COLUMN hash TEXT;
    "#,
    // 15: evals and shadow mode (#3); one running set per automation
    r#"
    ALTER TABLE runs ADD COLUMN eval_set TEXT;
    ALTER TABLE drafts ADD COLUMN shadow INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE eval_sets (
        id            TEXT PRIMARY KEY,
        automation_id TEXT NOT NULL,
        status        TEXT NOT NULL,
        actor         TEXT NOT NULL,
        fingerprint   TEXT NOT NULL,
        results       TEXT NOT NULL DEFAULT '[]',
        cost_usd      REAL,
        error         TEXT,
        started_at    TEXT NOT NULL,
        finished_at   TEXT,
        accepted_at   TEXT
    );
    CREATE INDEX eval_sets_automation ON eval_sets (automation_id, started_at);
    CREATE UNIQUE INDEX eval_sets_running ON eval_sets (automation_id) WHERE status = 'running';
    "#,
    // 16: checking a proposed rule with evals (#14): the proposal, the rule as checked
    r#"
    ALTER TABLE eval_sets ADD COLUMN proposal TEXT;
    ALTER TABLE eval_sets ADD COLUMN rule TEXT;
    CREATE INDEX eval_sets_proposal ON eval_sets (proposal, started_at);
    "#,
    // 17: what stopped a run, when one of its own limits did (#14)
    r#"
    ALTER TABLE runs ADD COLUMN stop TEXT;
    "#,
    // 18: settings Hangar suggests from its own records (#14 slice 5)
    r#"
    CREATE TABLE suggestions (
        id            TEXT PRIMARY KEY,
        automation_id TEXT NOT NULL,
        facet         TEXT NOT NULL,
        from_value    TEXT NOT NULL,
        to_value      TEXT NOT NULL,
        evidence      TEXT NOT NULL DEFAULT '[]',
        runs          INTEGER NOT NULL DEFAULT 0,
        days          INTEGER NOT NULL DEFAULT 0,
        cost_usd      REAL,
        status        TEXT NOT NULL,
        reason        TEXT,
        created_at    TEXT NOT NULL,
        decided_at    TEXT
    );
    CREATE INDEX suggestions_automation ON suggestions (automation_id, created_at);
    CREATE UNIQUE INDEX suggestions_open ON suggestions (automation_id, facet) WHERE status IN ('pending', 'applying');
    "#,
    // 19: the owner said a case reminder came too early (#14 slice 6)
    r#"
    CREATE TABLE reminder_feedback (
        item_id       TEXT PRIMARY KEY,
        case_id       TEXT NOT NULL,
        automation_id TEXT NOT NULL,
        after_days    INTEGER NOT NULL,
        at            TEXT NOT NULL
    );
    CREATE INDEX reminder_feedback_automation ON reminder_feedback (automation_id, at);
    "#,
    // 20: a check of a cheaper model with the automation's evals (#14 slice 7)
    r#"
    ALTER TABLE eval_sets ADD COLUMN candidate_model TEXT;
    "#,
    // 21: where the owner changed what triage set (#14 slice 8): only values, no text
    r#"
    CREATE TABLE triage_corrections (
        item_id TEXT NOT NULL,
        field   TEXT NOT NULL,
        claude  TEXT NOT NULL,
        yours   TEXT NOT NULL,
        at      TEXT NOT NULL,
        PRIMARY KEY (item_id, field)
    );
    CREATE INDEX triage_corrections_at ON triage_corrections (at);
    "#,
    // 22: knowledge gaps, searches runs made that found nothing (#14 slice 9):
    // the searched words only, kept 90 days; and the owner's marks on them
    r#"
    CREATE TABLE knowledge_gaps (
        run_id        TEXT NOT NULL,
        key           TEXT NOT NULL,
        automation_id TEXT NOT NULL,
        case_id       TEXT,
        terms         TEXT,
        packs         TEXT NOT NULL,
        at            TEXT NOT NULL,
        PRIMARY KEY (run_id, key)
    );
    CREATE INDEX knowledge_gaps_automation ON knowledge_gaps (automation_id, at);
    CREATE TABLE gap_marks (
        automation_id   TEXT NOT NULL,
        key             TEXT NOT NULL,
        dismissed_cases INTEGER,
        dismissed_at    TEXT,
        checked         TEXT,
        checked_at      TEXT,
        PRIMARY KEY (automation_id, key)
    );
    "#,
    // 23: who applied a learned rule when not the owner (#14 slice 14)
    r#"
    ALTER TABLE proposals ADD COLUMN applied_by TEXT;
    "#,
    // 24: a cheaper model tried beside the next real runs (#14 slice 15)
    r#"
    CREATE TABLE model_trials (
        id            TEXT PRIMARY KEY,
        automation_id TEXT NOT NULL,
        model         TEXT NOT NULL,
        print         TEXT NOT NULL,
        status        TEXT NOT NULL,
        reason        TEXT,
        outcome       TEXT,
        actor         TEXT NOT NULL,
        started_at    TEXT NOT NULL,
        ends_at       TEXT NOT NULL,
        finished_at   TEXT
    );
    CREATE INDEX model_trials_automation ON model_trials (automation_id, started_at);
    CREATE UNIQUE INDEX model_trials_running ON model_trials (automation_id) WHERE status = 'running';
    CREATE TABLE trial_pairs (
        trial_id  TEXT NOT NULL,
        real_run  TEXT NOT NULL,
        twin_run  TEXT,
        state     TEXT NOT NULL,
        at        TEXT NOT NULL,
        PRIMARY KEY (trial_id, real_run)
    );
    "#,
    // 25: lookups that scanned a whole table once per row on a long-used
    // home (a run's drafts, an action's drafts, audit entries of one kind)
    r#"
    CREATE INDEX drafts_by_run ON drafts (run_id);
    CREATE INDEX drafts_by_action ON drafts (action, created_at);
    CREATE INDEX audit_by_action ON audit (action, at);
    "#,
    // 26: since when an event source has failed, poll after poll (#22)
    r#"
    ALTER TABLE trigger_state ADD COLUMN failing_since TEXT;
    ALTER TABLE trigger_state ADD COLUMN failing_raised INTEGER NOT NULL DEFAULT 0;
    "#,
    // 27: offers to stop suggesting a family on one element (#14 slice 17)
    r#"
    CREATE TABLE skip_offers (
        id         TEXT PRIMARY KEY,
        element    TEXT NOT NULL,
        family     TEXT NOT NULL,
        words      TEXT NOT NULL DEFAULT '[]',
        status     TEXT NOT NULL,
        upto       TEXT NOT NULL,
        reason     TEXT,
        created_at TEXT NOT NULL,
        decided_at TEXT
    );
    CREATE UNIQUE INDEX skip_offers_open ON skip_offers (element, family) WHERE status IN ('pending', 'applying');
    CREATE INDEX skip_offers_element ON skip_offers (element, created_at);
    "#,
    // 28: an automation's drafts per action, for the actions it uses (#23)
    r#"
    CREATE INDEX drafts_by_automation ON drafts (automation_id, created_at);
    "#,
    // 29: alerts (#26): Hangar's own words for each, their deliveries to
    // channels, and each channel's status
    r#"
    CREATE TABLE alerts (
        id         TEXT PRIMARY KEY,
        at         TEXT NOT NULL,
        kind       TEXT NOT NULL,
        automation TEXT,
        link       TEXT,
        text       TEXT NOT NULL,
        sent_to    TEXT NOT NULL DEFAULT ''
    );
    CREATE INDEX alerts_by_time ON alerts (at DESC);
    CREATE TABLE alert_deliveries (
        id       TEXT PRIMARY KEY,
        alert_id TEXT NOT NULL,
        channel  TEXT NOT NULL,
        kind     TEXT NOT NULL,
        state    TEXT NOT NULL,
        attempts INTEGER NOT NULL DEFAULT 0,
        code     INTEGER NOT NULL DEFAULT 0,
        at       TEXT NOT NULL,
        next_try TEXT
    );
    CREATE INDEX alert_deliveries_by_channel ON alert_deliveries (channel, kind, at);
    CREATE INDEX alert_deliveries_pending ON alert_deliveries (state);
    CREATE TABLE alert_channels (
        channel       TEXT PRIMARY KEY,
        last_sent     TEXT,
        last_code     INTEGER,
        failing_since TEXT,
        told          INTEGER NOT NULL DEFAULT 0
    );
    "#,
    // 30: alerts in a daily summary (#31). A waiting delivery keeps its
    // automation (the alert row may be pruned first) and is claimed under a
    // batch; a channel (or `macos`) records its last summary and next retry.
    r#"
    ALTER TABLE alert_deliveries ADD COLUMN automation TEXT;
    ALTER TABLE alert_deliveries ADD COLUMN batch TEXT;
    ALTER TABLE alert_channels ADD COLUMN digest_on TEXT;
    ALTER TABLE alert_channels ADD COLUMN digest_at TEXT;
    ALTER TABLE alert_channels ADD COLUMN digest_retry TEXT;
    CREATE INDEX alert_deliveries_by_state ON alert_deliveries (channel, state);
    "#,
    // 31: whether an event source's first successful poll is behind it (#40
    // RUN-F03); a source that already saw events is.
    r#"
    ALTER TABLE trigger_state ADD COLUMN seeded INTEGER NOT NULL DEFAULT 0;
    UPDATE trigger_state SET seeded = 1 WHERE EXISTS (SELECT 1 FROM seen_events WHERE seen_events.automation_id = trigger_state.automation_id);
    "#,
    // 32: an event seen without an outcome now means a claim whose run never
    // got recorded (#40 Y3-F07); the ones that exist predate outcomes and
    // were the first poll's.
    r#"
    UPDATE seen_events SET outcome = 'seeded' WHERE outcome IS NULL;
    "#,
    // 33: the owner `claude` is now `agent` (any AI tool): items, the value
    // triage set on them, and the owner values of recorded corrections. The
    // hash-chained audit log keeps what it recorded.
    r#"
    UPDATE action_items SET owner = 'agent' WHERE owner = 'claude';
    UPDATE action_items SET triage = json_set(triage, '$.set_owner', 'agent') WHERE json_valid(triage) AND json_extract(triage, '$.set_owner') = 'claude';
    UPDATE triage_corrections SET claude = 'agent' WHERE field = 'owner' AND claude = 'claude';
    UPDATE triage_corrections SET yours = 'agent' WHERE field = 'owner' AND yours = 'claude';
    "#,
    // 34: the friction log (#41), append-only: kinds, ids, counts, durations and
    // times only. There is no text column, and nothing here is ever sent anywhere.
    r#"
    CREATE TABLE friction (
        id          INTEGER PRIMARY KEY AUTOINCREMENT,
        session     TEXT NOT NULL,
        kind        TEXT NOT NULL,
        element     TEXT,
        entity      TEXT,
        automation  TEXT,
        action      TEXT,
        how         TEXT,
        bucket      TEXT,
        count       INTEGER,
        duration_ms INTEGER,
        flag        INTEGER,
        mono_ms     INTEGER NOT NULL,
        at          TEXT NOT NULL
    );
    CREATE INDEX friction_by_time ON friction (at);
    "#,
    // 35: deciding a draft from a chat (#43). One offer per message posted;
    // its buttons' tokens are kept as hashes, never as the secret in the button.
    r#"
    CREATE TABLE remote_offers (
        id          TEXT PRIMARY KEY,
        draft_id    TEXT NOT NULL,
        channel     TEXT NOT NULL,
        text_hash   TEXT NOT NULL,
        chat        TEXT NOT NULL,
        message_ref TEXT NOT NULL,
        created_at  TEXT NOT NULL,
        expires_at  TEXT NOT NULL,
        state       TEXT NOT NULL,
        decided_via TEXT
    );
    CREATE INDEX remote_offers_by_draft ON remote_offers (draft_id);
    CREATE TABLE remote_tokens (
        token_hash TEXT PRIMARY KEY,
        offer_id   TEXT NOT NULL,
        verb       TEXT NOT NULL,
        used_at    TEXT
    );
    CREATE INDEX remote_tokens_by_offer ON remote_tokens (offer_id);
    "#,
    // 36: an autopilot stopped by the owner's doubt (#44): the durable fact that
    // outlives a switch-back that could not be written to the file.
    r#"
    CREATE TABLE autopilot_stops (
        automation_id TEXT NOT NULL,
        action        TEXT NOT NULL,
        at            TEXT NOT NULL,
        why           TEXT NOT NULL,
        draft_id      TEXT NOT NULL,
        reported      TEXT,
        PRIMARY KEY (automation_id, action)
    );
    -- Whether a proposal's reason is text the owner typed (a rejection's reason). Every
    -- other reason is a note Hangar wrote. Older rejections carry the owner's own words.
    ALTER TABLE proposals ADD COLUMN reason_by_owner INTEGER NOT NULL DEFAULT 0;
    UPDATE proposals SET reason_by_owner = 1 WHERE status = 'rejected' AND reason IS NOT NULL;
    "#,
    // 37: the digest of the draft's action as it was when the draft was proposed (#45): a batch refuses a
    // draft whose action is not that any more, however long Hangar was stopped between. Older drafts have none.
    r#"
    ALTER TABLE drafts ADD COLUMN action_hash TEXT;
    "#,
    // 38: interrupting only when it is worth it (#50). Snoozes are rows with the time they end: whether a
    // row is hidden is computed from `until` when it is read, never from a timer, so a stopped Hangar
    // loses none. A held delivery remembers what held it (`held_as`: the daily summary, the digest
    // or quiet hours) so a claim that is undone puts it back where it was.
    r#"
    CREATE TABLE snoozes (
        key              TEXT PRIMARY KEY,
        kind             TEXT NOT NULL,
        until            TEXT NOT NULL,
        silence_critical INTEGER NOT NULL DEFAULT 0,
        created_at       TEXT NOT NULL,
        returned_at      TEXT
    );
    ALTER TABLE alert_deliveries ADD COLUMN held_as TEXT;
    -- What an alert declared about itself when it was raised: its urgency rule, when it lapses, whether a snooze
    -- may hold it back (JSON). Older alerts have none, and are read as always delivered.
    ALTER TABLE alerts ADD COLUMN rules TEXT;
    UPDATE alert_deliveries SET held_as = 'digest' WHERE state IN ('digest', 'digesting');
    "#,
    // 39: what a snooze was set on, and which alerts held for this Mac were shown (#50 review). A snooze
    // names the cause it was set on (a hold's run), so a new cause is never pre-snoozed; a held Mac alert
    // is shown once by its id (`released_at`), never by a time that a later insert could fall behind.
    r#"
    ALTER TABLE snoozes ADD COLUMN cause TEXT NOT NULL DEFAULT '';
    ALTER TABLE alerts ADD COLUMN released_at TEXT;
    UPDATE alerts SET released_at = at
      WHERE (',' || sent_to || ',') LIKE '%,macos (summary),%'
        AND at <= coalesce((SELECT digest_at FROM alert_channels WHERE channel = 'macos'), '0');
    UPDATE alerts SET released_at = at
      WHERE (',' || sent_to || ',') LIKE '%,macos (low),%'
        AND at <= coalesce((SELECT digest_at FROM alert_channels WHERE channel = 'macos-low'), '0');
    UPDATE alerts SET released_at = at
      WHERE (',' || sent_to || ',') LIKE '%,macos (quiet),%'
        AND at <= coalesce((SELECT digest_at FROM alert_channels WHERE channel = 'macos-quiet'), '0');
    "#,
    // 40: when a need's cause began (#50 review): a disk that went low, a health check that started failing. A snooze
    // names the episode it was set in, so a new episode is never pre-snoozed, and reading never has to guess when
    // one ended: only the event that knows (the check passing) ends it.
    r#"
    CREATE TABLE episodes (
        key   TEXT PRIMARY KEY,
        since TEXT NOT NULL
    );
    "#,
    // 41: what kind of run each row is (#64), written by the code that creates the run. The column has no default, so a
    // run saved without a kind cannot be read back as `real` by mistake. Old rows are filled once, from the signals
    // that were all there was: no eval set is a real run, a `trial:` set a model trial's twin, an `example-` set a
    // shadow try of an example, any other set an eval. Nothing reads those signals after this.
    r#"
    ALTER TABLE runs ADD COLUMN kind TEXT;
    UPDATE runs SET kind = CASE
        WHEN eval_set IS NULL THEN 'real'
        WHEN substr(eval_set, 1, 6) = 'trial:' THEN 'trial'
        WHEN substr(eval_set, 1, 8) = 'example-' THEN 'shadow'
        ELSE 'eval'
    END;
    "#,
    // 42: the database decides "once" (#63). A unique index and an idempotent insert replace the in-process
    // claim sets and locks: one open chat offer per draft and channel, and one row of each one-time friction step
    // per entity (the setup steps have no entity: they are once per home). A home that already holds
    // duplicates keeps the earliest of each and loses nothing else: later open offers are closed and their
    // tokens used up (the message stays in the chat and says so when pressed), later friction rows are deleted.
    r#"
    -- Which configuration of the channel an offer was made under (a fingerprint of the bot and chat, never a
    -- token). Offers that were made before it was recorded are `unknown`, which never matches a real one.
    ALTER TABLE remote_offers ADD COLUMN config TEXT NOT NULL DEFAULT 'unknown';
    UPDATE remote_tokens SET used_at = COALESCE(used_at, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
     WHERE offer_id IN (
        SELECT o.id FROM remote_offers o WHERE o.state = 'open' AND EXISTS (
            SELECT 1 FROM remote_offers k WHERE k.state = 'open' AND k.draft_id = o.draft_id AND k.channel = o.channel
               AND (k.created_at < o.created_at OR (k.created_at = o.created_at AND k.rowid < o.rowid))));
    UPDATE remote_offers SET state = 'closed'
     WHERE state = 'open' AND EXISTS (
        SELECT 1 FROM remote_offers k WHERE k.state = 'open' AND k.draft_id = remote_offers.draft_id AND k.channel = remote_offers.channel
           AND (k.created_at < remote_offers.created_at OR (k.created_at = remote_offers.created_at AND k.rowid < remote_offers.rowid)));
    CREATE UNIQUE INDEX remote_offers_open ON remote_offers (draft_id, channel) WHERE state = 'open';
    DELETE FROM friction
     WHERE kind IN ('new.enabled', 'new.first_run', 'setup.first_good_try', 'setup.first_good_run')
       AND id NOT IN (
        SELECT min(id) FROM friction
         WHERE kind IN ('new.enabled', 'new.first_run', 'setup.first_good_try', 'setup.first_good_run')
         GROUP BY kind, ifnull(entity, ''));
    CREATE UNIQUE INDEX friction_once ON friction (kind, ifnull(entity, ''))
        WHERE kind IN ('new.enabled', 'new.first_run', 'setup.first_good_try', 'setup.first_good_run');
    "#,
    // 43: automatic retries of runs that failed for a passing reason (#73). The primary key allows one retry per failed
    // run and the unique index one row per attempt of a chain; `pending -> started` and `-> dropped` are single
    // compare-and-set updates, so a retry is never started twice, in this process or another. A pending row survives
    // a restart (`due_at` is a time, not a timer).
    r#"
    CREATE TABLE auto_retries (
        run_id        TEXT PRIMARY KEY,
        automation_id TEXT NOT NULL,
        root_id       TEXT NOT NULL,
        attempt       INTEGER NOT NULL,
        cause         TEXT NOT NULL,
        due_at        TEXT NOT NULL,
        state         TEXT NOT NULL,
        why           TEXT,
        new_run_id    TEXT,
        created_at    TEXT NOT NULL,
        settled_at    TEXT
    );
    CREATE UNIQUE INDEX auto_retries_attempt ON auto_retries (root_id, attempt);
    CREATE INDEX auto_retries_due ON auto_retries (state, due_at);
    CREATE INDEX auto_retries_new_run ON auto_retries (new_run_id);
    -- The number an alert's sentence was made from, so a send that resumes after a restart says the same.
    ALTER TABLE alerts ADD COLUMN count INTEGER;
    "#,
    // 44: away mode (#71). What happens once on a return is the database's (AGENTS.md, rule 8): one folded "you are
    // back" message per target and period (`away_back`: `due` when the return is recorded, for the channels set up
    // then; `sending` while a pass has it; `sent`; put back to `due` when the post fails or a start finds it cut
    // off), and one record of each return (`away_returns`: how many rows waited, and when they were cleared). Counts
    // and times only, never text. The period itself is state (`state/away.json`), not a row, so it can be read
    // without waiting on the database, as the alert settings are.
    r#"
    CREATE TABLE away_back (
        episode    TEXT NOT NULL,
        target     TEXT NOT NULL,
        state      TEXT NOT NULL CHECK (state IN ('due', 'sending', 'sent')),
        at         TEXT NOT NULL,
        PRIMARY KEY (episode, target)
    );
    CREATE TABLE away_returns (
        episode     TEXT PRIMARY KEY,
        returned_at TEXT NOT NULL,
        waiting     INTEGER NOT NULL,
        away_ms     INTEGER NOT NULL,
        cleared_at  TEXT
    );
    "#,
    // 45: send unless you stop it (#75). One countdown per draft, ever: the primary key is the "once", so a draft that
    // goes back to the Inbox (a stop, an undo, a restart) never gets a second one. Moves are single compare-and-set
    // updates the caller acts on only when its own update took the row (AGENTS.md, rule 8): `awaiting` (no notification
    // has reached the owner) -> `running` <-> `paused` -> `firing` -> `sent`, or out of any of them to `stopped`,
    // `approved`, `ended` (with `why`), `undone` (its send was undone; `undone_off` once the step was switched back).
    // `due_at` is a time, not a timer, so a countdown survives a restart; `remaining_secs` is what a pause keeps;
    // `checked_at` is the last pass that saw it count. `seen` is what the owner was shown when it started.
    r#"
    CREATE TABLE send_countdowns (
        draft_id       TEXT PRIMARY KEY,
        automation_id  TEXT NOT NULL,
        action         TEXT NOT NULL,
        delay_secs     INTEGER NOT NULL,
        state          TEXT NOT NULL CHECK (state IN
            ('awaiting', 'running', 'paused', 'firing', 'sent', 'stopped', 'approved', 'ended', 'undone', 'undone_off', 'returned')),
        created_at     TEXT NOT NULL,
        delivered_at   TEXT,
        delivered_via  TEXT,
        delivered_seen TEXT,
        started_at     TEXT,
        seen           TEXT,
        due_at         TEXT,
        remaining_secs INTEGER,
        checked_at     TEXT,
        paused_for     TEXT,
        ended_at       TEXT,
        why            TEXT
    );
    CREATE INDEX send_countdowns_state ON send_countdowns (state);
    CREATE INDEX send_countdowns_action ON send_countdowns (automation_id, action, ended_at);
    -- An offer whose Stop is about to run out is replaced by a fresh one posted while the old one still answers: the old
    -- one is `retiring`, which frees the one-open-offer claim for the fresh one and nothing else.
    ALTER TABLE remote_offers ADD COLUMN retiring INTEGER NOT NULL DEFAULT 0;
    DROP INDEX remote_offers_open;
    CREATE UNIQUE INDEX remote_offers_open ON remote_offers (draft_id, channel) WHERE state = 'open' AND retiring = 0;
    "#,
    // 46: Change… (#83). One row per applied change, with the exact text of every file it touched before and after, so Undo
    // puts exactly that back (and only if the files are still as it left them). The audit log holds counts and the id.
    r#"
    CREATE TABLE changes (
        id               TEXT PRIMARY KEY,
        automation_id    TEXT NOT NULL,
        applied_at       TEXT NOT NULL,
        reverted_at      TEXT,
        state            TEXT NOT NULL CHECK (state IN ('applying', 'applied', 'reverted', 'rolled_back')),
        sentence         TEXT NOT NULL,
        files            TEXT NOT NULL,
        included         INTEGER NOT NULL,
        total            INTEGER NOT NULL,
        widening_offered INTEGER NOT NULL,
        widening_ticked  INTEGER NOT NULL,
        checked          TEXT NOT NULL,
        cost_usd         REAL
    );
    CREATE INDEX changes_automation ON changes (automation_id, applied_at);
    "#,
    // 47: where a snooze was asked for (#80): `telegram` or `slack` for a short reply in a chat, NULL in the Inbox. The Inbox
    // shows it ("snoozed from Slack"), and when the snooze ends it names the chat the draft is offered in again, once:
    // `reoffered_at` is set when that is done (posted, or refused for a reason that will not pass), and while a post keeps
    // failing `reoffer_tries` and `reoffer_after` hold the backoff. Nothing decides on any of it: the offer passes the usual gate.
    r#"
    ALTER TABLE snoozes ADD COLUMN via TEXT;
    ALTER TABLE snoozes ADD COLUMN reoffered_at TEXT;
    ALTER TABLE snoozes ADD COLUMN reoffer_tries INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE snoozes ADD COLUMN reoffer_after TEXT;
    -- The chats whose live message a snooze closed (`telegram,slack`), offered in again when it ends; each is taken off the
    -- list as it is done. NULL for a snooze that closed none.
    ALTER TABLE snoozes ADD COLUMN reoffer_on TEXT;
    -- How a draft was decided in a chat when it was not a button: `reply` (#80, #85). NULL for a button.
    ALTER TABLE remote_offers ADD COLUMN decided_by TEXT;
    "#,
    // 48: Fix all safe (#74). One row per fix a batch made or refused, and the journal of each: written `pending` before the
    // file is, with the changed lines and the hash of the file before and after (all Undo keeps of a file), then `applied`.
    r#"
    CREATE TABLE batch_fixes (
        id            TEXT PRIMARY KEY,
        batch         TEXT NOT NULL,
        seq           INTEGER NOT NULL,
        kind          TEXT NOT NULL CHECK (kind IN ('definition', 'level', 'reindex')),
        subject       TEXT NOT NULL,
        file          TEXT,
        words         TEXT NOT NULL,
        suggestions   TEXT NOT NULL,
        patch         TEXT,
        before_hash   TEXT,
        after_hash    TEXT,
        state         TEXT NOT NULL CHECK (state IN ('pending', 'applied', 'reverted', 'refused')),
        why           TEXT,
        applied_at    TEXT NOT NULL,
        reverted_at   TEXT
    );
    CREATE INDEX batch_fixes_batch ON batch_fixes (batch, seq);
    CREATE INDEX batch_fixes_open ON batch_fixes (state, applied_at);
    "#,
    // 49: A learned rule that turned out worse tells the owner once (#78): the notice is claimed by compare-and-set on this
    // mark, not read back from the audit log. Rules already told about keep their notice.
    r#"
    ALTER TABLE proposals ADD COLUMN worse_told_at TEXT;
    UPDATE proposals SET worse_told_at = (SELECT min(at) FROM audit WHERE action = 'rule.worse' AND subject = 'proposal:' || proposals.id);
    "#,
    // 50: Routines become schedules (#77). The automations that finished a run just before the owner's starts are found
    // by one range over `finished_at`; before this index that was a scan of every run.
    r#"
    CREATE INDEX runs_by_finished ON runs (finished_at) WHERE finished_at IS NOT NULL;
    "#,
    // 51: The digest time and quiet hours from the owner's own times (#76). They read a few kinds of friction event over
    // 28 days; this index keeps that a range over the kinds asked for, not a scan of a log of up to 200,000 events.
    r#"
    CREATE INDEX friction_by_kind ON friction (kind, at);
    "#,
    // 52: Talk it through (#86). One row per half-finished conversation, kept so the owner can pick it up later; the engine's
    // own JSON in `state`. Deleted at Save, at Discard and after a week untouched.
    r#"
    CREATE TABLE conversations (
        id         TEXT PRIMARY KEY,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        state      TEXT NOT NULL
    );
    CREATE INDEX conversations_updated ON conversations (updated_at);
    "#,
    // 53: The weekly recap (#79). One row per week and target the recap was made for: the primary key is the "once"
    // (a week ends on one date, `week`), and a claim is an insert that does nothing when the row is there
    // (AGENTS.md, rule 8). `sending` is claimed, `held` waits for quiet hours or away mode to end (the pick day has
    // passed, so only a row says it is still owed), `retry` failed and is claimed again after a wait (at most `tries`
    // times), `sent`, `refused` and `failed` are done, `skipped` is a week the owner picked the day during. The week's
    // figures are not kept: they are counted from the records when the recap is built. A recap is built on every
    // draw of Today, so the three ranges it counts are indexes: real runs by creation, drafts by decision, the ledger by time.
    r#"
    CREATE TABLE recaps (
        week   TEXT NOT NULL,
        target TEXT NOT NULL,
        state  TEXT NOT NULL CHECK (state IN ('sending', 'held', 'retry', 'sent', 'refused', 'failed', 'skipped')),
        at     TEXT NOT NULL,
        tries  INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (week, target)
    );
    CREATE INDEX runs_by_created ON runs (created_at) WHERE kind = 'real';
    CREATE INDEX drafts_by_decided ON drafts (decided_at) WHERE decided_at IS NOT NULL;
    CREATE INDEX spend_by_at ON spend (at);
    "#,
    // 54: One notification record per alert and channel (#68). `alert_deliveries` is the record: a row per alert and channel
    // (`slot`, a unique index, the database's "once"), holding the alert's one notification in whatever form it takes: held
    // (`digest`, `low`, `quiet`, `suppressed`), claimed (`pending` a plain send, `offering` a chat offer, `digesting` a
    // folded message; each with its `holder` and `claimed_at`, and `was`, the state to return to), then `sent`, `offered`
    // (the offer's `message_ref` and `offer_id`), `failed`, `dropped`, `folded` or `digested`. `remote_offers` keeps only
    // what a posted message needs (its buttons' tokens, expiry and decision). Every path is a compare-and-set on the row.
    // The tables as they were are kept as `*_pre68` for 30 days: the backfill changes states in place, and a copy is what lets a
    // bad one be compared by hand. They hold chat ids and message references, so Hangar drops them itself once they are old
    // (`kept_copies`, read at each start by `Store::drop_expired_copies`).
    r#"
    CREATE TABLE IF NOT EXISTS alert_deliveries_pre68 AS SELECT * FROM alert_deliveries;
    CREATE TABLE IF NOT EXISTS remote_offers_pre68 AS SELECT * FROM remote_offers;
    ALTER TABLE alert_deliveries ADD COLUMN slot TEXT;
    ALTER TABLE alert_deliveries ADD COLUMN holder TEXT;
    ALTER TABLE alert_deliveries ADD COLUMN claimed_at TEXT;
    ALTER TABLE alert_deliveries ADD COLUMN was TEXT;
    ALTER TABLE alert_deliveries ADD COLUMN offer_id TEXT;
    ALTER TABLE alert_deliveries ADD COLUMN message_ref TEXT;
    -- A plain message given because no offer was tried (the draft was still being checked): the delivery check may upgrade it.
    ALTER TABLE alert_deliveries ADD COLUMN unoffered INTEGER NOT NULL DEFAULT 0;
    CREATE UNIQUE INDEX IF NOT EXISTS alert_deliveries_slot ON alert_deliveries (slot);
    -- The delivery check finds a draft's approval alert by its link.
    CREATE INDEX IF NOT EXISTS alerts_by_approval_link ON alerts (link, at) WHERE kind = 'approval';
    CREATE TABLE IF NOT EXISTS kept_copies (name TEXT PRIMARY KEY, drop_after TEXT NOT NULL);
    INSERT OR IGNORE INTO kept_copies (name, drop_after) VALUES
        ('alert_deliveries_pre68', strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', '+30 days')),
        ('remote_offers_pre68', strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', '+30 days'));
    -- BACKFILL 54: the data half. It is written to be run again with no further effect: a copy is kept once, a statement
    -- changes only what has not been changed, and an insert does nothing where its slot is taken.
    -- A held row whose alert went out through a twin row (a promotion that stopped between the send and the settling
    -- of the held one) is the twin's: it must not be released and sent again.
    UPDATE alert_deliveries SET state = 'promoted'
     WHERE state IN ('digest', 'low', 'quiet') AND EXISTS (
        SELECT 1 FROM alert_deliveries t WHERE t.alert_id = alert_deliveries.alert_id AND t.channel = alert_deliveries.channel
           AND t.id <> alert_deliveries.id AND t.state IN ('pending', 'sent', 'failed') AND t.at >= alert_deliveries.at);
    -- One row per alert and channel takes the slot: the latest one that is not a superseded (promoted) row.
    UPDATE alert_deliveries SET slot = alert_id || '|' || channel
     WHERE slot IS NULL AND state <> 'promoted'
       AND id IN (SELECT id FROM (SELECT id, row_number() OVER (PARTITION BY alert_id, channel ORDER BY at DESC, rowid DESC) AS rn
                                    FROM alert_deliveries WHERE state <> 'promoted') WHERE rn = 1)
       AND NOT EXISTS (SELECT 1 FROM alert_deliveries s WHERE s.slot = alert_deliveries.alert_id || '|' || alert_deliveries.channel);
    -- What a stopped process had claimed is old: the sweep (or the start) finishes it.
    UPDATE alert_deliveries SET holder = 'before-68', claimed_at = at WHERE state IN ('pending', 'digesting') AND claimed_at IS NULL;
    -- Each offer, with the approval alert it was made for (the latest before it, else the earliest after it; an offer
    -- whose alert is gone keeps a stand-in id, so its claim is still finished).
    DROP VIEW IF EXISTS offer_alert_68;
    CREATE TEMP VIEW offer_alert_68 AS
        SELECT o.id AS offer_id, o.draft_id, o.channel, o.message_ref, o.created_at,
               COALESCE((SELECT a.id FROM alerts a WHERE a.kind = 'approval' AND a.link = 'inbox/' || o.draft_id
                          ORDER BY (a.at <= o.created_at) DESC, a.at DESC LIMIT 1), 'draft:' || o.draft_id) AS alert_id
          FROM remote_offers o WHERE o.channel <> 'desktop' AND o.draft_id NOT LIKE 'test-%';
    -- A chat's offer is the alert's one notification when no row says so yet: posted is `offered`; claimed and not
    -- posted is `offering`, finished by the sweep when its lease is out (what the old sweep did to it).
    INSERT INTO alert_deliveries (id, alert_id, channel, kind, state, attempts, code, at, automation, slot, offer_id, message_ref, holder, claimed_at)
        SELECT 'n68-' || v.offer_id, v.alert_id, v.channel, 'approval', CASE WHEN v.message_ref <> '' THEN 'offered' ELSE 'offering' END, 0, 0,
               v.created_at, (SELECT a.automation FROM alerts a WHERE a.id = v.alert_id), v.alert_id || '|' || v.channel, v.offer_id, v.message_ref,
               CASE WHEN v.message_ref = '' THEN 'before-68' END, CASE WHEN v.message_ref = '' THEN v.created_at END
          FROM offer_alert_68 v
         WHERE v.offer_id IN (SELECT o.id FROM remote_offers o WHERE o.state = 'open' OR o.message_ref <> '')
           AND NOT EXISTS (SELECT 1 FROM alert_deliveries d WHERE d.offer_id = v.offer_id)
         ORDER BY v.created_at
        ON CONFLICT(slot) DO NOTHING;
    -- A claim with no message over a row that was dropped (its channel was removed, say): the old sweep sent the plain message
    -- there, so the dropped row becomes the claim and the sweep finishes it as before. Over any other row nothing was owed.
    UPDATE alert_deliveries SET state = 'offering', holder = 'before-68', claimed_at = (SELECT v.created_at FROM offer_alert_68 v
         WHERE v.alert_id = alert_deliveries.alert_id AND v.channel = alert_deliveries.channel AND v.message_ref = '' LIMIT 1),
        offer_id = (SELECT v.offer_id FROM offer_alert_68 v
         WHERE v.alert_id = alert_deliveries.alert_id AND v.channel = alert_deliveries.channel AND v.message_ref = '' LIMIT 1)
     WHERE state = 'dropped' AND slot IS NOT NULL AND EXISTS (
        SELECT 1 FROM offer_alert_68 v JOIN remote_offers o ON o.id = v.offer_id
         WHERE o.state = 'open' AND v.message_ref = '' AND v.alert_id = alert_deliveries.alert_id AND v.channel = alert_deliveries.channel);
    -- A row that already existed for the alert (it was plain-sent, folded, held...) learns its posted offer: delivered
    -- ones become `offered`, so a later check does not offer again; waiting ones stay waiting and are told by the offer.
    UPDATE alert_deliveries SET
        offer_id = (SELECT v.offer_id FROM offer_alert_68 v WHERE v.alert_id = alert_deliveries.alert_id AND v.channel = alert_deliveries.channel
                       AND v.message_ref <> '' ORDER BY v.created_at DESC LIMIT 1),
        message_ref = (SELECT v.message_ref FROM offer_alert_68 v WHERE v.alert_id = alert_deliveries.alert_id AND v.channel = alert_deliveries.channel
                       AND v.message_ref <> '' ORDER BY v.created_at DESC LIMIT 1),
        state = CASE WHEN state IN ('sent', 'failed', 'dropped', 'folded', 'digested', 'suppressed') THEN 'offered' ELSE state END
     WHERE offer_id IS NULL AND slot IS NOT NULL AND EXISTS (
        SELECT 1 FROM offer_alert_68 v WHERE v.alert_id = alert_deliveries.alert_id AND v.channel = alert_deliveries.channel AND v.message_ref <> '');
    -- A claim with no message that no `offering` row owns (its row was there already) is closed: the row's own state
    -- says what is still to be delivered, and its buttons were never posted.
    UPDATE remote_tokens SET used_at = COALESCE(used_at, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
     WHERE offer_id IN (SELECT o.id FROM remote_offers o WHERE o.state = 'open' AND o.message_ref = ''
                           AND o.channel <> 'desktop' AND o.draft_id NOT LIKE 'test-%'
                           AND o.id NOT IN (SELECT offer_id FROM alert_deliveries WHERE offer_id IS NOT NULL AND state = 'offering'));
    UPDATE remote_offers SET state = 'closed'
     WHERE state = 'open' AND message_ref = '' AND channel <> 'desktop' AND draft_id NOT LIKE 'test-%'
       AND id NOT IN (SELECT offer_id FROM alert_deliveries WHERE offer_id IS NOT NULL AND state = 'offering');
    DROP VIEW offer_alert_68;
    "#,
    // 55: A pack whose remote source waits for the owner's approval is not failing (#88 review): what it waits for is kept
    // apart from `error`, so health can say "approve it" and the page does not call it a failed refresh.
    r#"
    ALTER TABLE knowledge_state ADD COLUMN waiting TEXT;
    "#,
    // 56: One owner's Retry per failed run (#88 R04-F006). The primary key is the "once": the request whose insert took the
    // row starts the run; a second click, tab or API call finds it taken. `new_run_id` is the run it became.
    r#"
    CREATE TABLE manual_retries (
        run_id     TEXT PRIMARY KEY,
        new_run_id TEXT,
        claimed_at TEXT NOT NULL
    );
    "#,
    // 57: A notice that goes out once is claimed by a unique key, not found by reading the audit log first (two processes
    // or two racing starts both read "not yet"). What the audit log already recorded is carried over, so the upgrade
    // repeats no notice.
    r#"
    CREATE TABLE once (
        key TEXT PRIMARY KEY,
        at  TEXT NOT NULL
    );
    INSERT OR IGNORE INTO once (key, at)
        SELECT action || '|' || subject, min(at) FROM audit
         WHERE action IN ('budget.reached', 'budget.warned', 'knowledge.derive_waiting', 'model.worse')
         GROUP BY action, subject;
    "#,
    // 58: An item that is raised once for the whole machine (the sweep that could not look for processes, #88 mcr-7) takes
    // a key: the unique index is the "once" and `Store::save_item_once` an insert that does nothing when the key is
    // taken (AGENTS.md, rule 8). A resolved item gives its key up (`write_item`), so the next occurrence raises a new
    // one. An unresolved duplicate a home already holds is dropped, keeping the earliest.
    r#"
    ALTER TABLE action_items ADD COLUMN once_key TEXT;
    UPDATE action_items SET status = 'dropped', drop_reason = 'A duplicate of an item that is still open',
           resolved_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')
     WHERE title = 'Could not check for processes runs left running' AND status IN ('open', 'in_progress', 'blocked')
       AND rowid NOT IN (SELECT min(rowid) FROM action_items
                          WHERE title = 'Could not check for processes runs left running' AND status IN ('open', 'in_progress', 'blocked'));
    UPDATE action_items SET once_key = 'blind-sweep'
     WHERE title = 'Could not check for processes runs left running' AND status IN ('open', 'in_progress', 'blocked');
    CREATE UNIQUE INDEX action_items_once ON action_items (once_key) WHERE once_key IS NOT NULL;
    "#,
    // 59: A manual Retry's claim carries a token, and the run it queued is linked to the claim in the transaction that saves
    // the run (`Store::save_run_for_manual_retry`), so "a run was started" is the database's, not an audit row's, and a
    // claimant that was taken over cannot settle the taker's claim (#88 review runner2-1, runner2-2).
    r#"
    ALTER TABLE manual_retries ADD COLUMN token TEXT;
    -- A claim of the earlier version whose run was queued but whose link was never written is linked now, so it stays
    -- "started" and is never taken over (#88 review runner3-1). Only the run that claim queued: the owner's own Retry
    -- (actor me, trigger retry) audited within the claim's window, not a focused re-run of the same run (its context
    -- names it), not an automatic retry (actor hangar), and not a run another claim already holds (#88 review rest4-1).
    UPDATE manual_retries SET new_run_id = (
        SELECT r.id FROM audit a JOIN runs r ON a.subject = 'run:' || r.id
         WHERE a.action = 'run.queued' AND a.actor = 'me' AND json_valid(a.detail)
           AND json_extract(a.detail, '$.retry_of') = manual_retries.run_id
           AND json_extract(a.detail, '$.trigger') = 'retry'
           AND julianday(a.at) >= julianday(manual_retries.claimed_at)
           AND julianday(a.at) <= julianday(manual_retries.claimed_at) + 5.0 / 1440
           AND NOT COALESCE(json_valid(r.context) AND json_extract(r.context, '$.rerun_of') = manual_retries.run_id, 0)
           AND NOT EXISTS (SELECT 1 FROM manual_retries o WHERE o.new_run_id = r.id)
         ORDER BY a.at LIMIT 1)
     WHERE new_run_id IS NULL;
    "#,
    // 60: Pages kept in Notion or Confluence (#90). A draft for a page action keeps what Hangar read and wrote (`page`, JSON).
    // `page_writes` is Hangar's own record of every page it wrote: a page an action created is one it may change again,
    // and that is known from this table only, never from a run's words. A created page is recorded once per action
    // (the unique index), and an Undo is claimed once (`undo`: NULL available, `claimed` in progress, `done`).
    r#"
    ALTER TABLE drafts ADD COLUMN page TEXT;
    CREATE TABLE page_writes (
        draft_id TEXT PRIMARY KEY,
        action TEXT NOT NULL,
        provider TEXT NOT NULL,
        page_id TEXT NOT NULL,
        created INTEGER NOT NULL,
        at TEXT NOT NULL,
        after_hash TEXT,
        undo TEXT,
        undone_at TEXT
    );
    CREATE UNIQUE INDEX page_writes_created ON page_writes (action, provider, page_id) WHERE created = 1;
    CREATE INDEX page_writes_page ON page_writes (provider, page_id);
    "#,
    // 61: A knowledge pack that arrived with an imported automation (#89) waits for the owner's Reindex: nothing indexes,
    // pulls or serves it until then. The row is the hold, written before the pack's file exists; only the owner's
    // Reindex deletes it, and the delete's row count says who did.
    r#"
    CREATE TABLE knowledge_hold (
        knowledge_id TEXT PRIMARY KEY,
        held_at      TEXT NOT NULL
    );
    "#,
];

/// Bring the schema up to date. Two processes opening one old home at once: each migration runs in an
/// immediate transaction that reads the version again, so one applies it and the other waits (the busy
/// timeout) and then sees it done. A database newer than this binary is refused, not run against.
pub(crate) fn migrate(conn: &mut Connection) -> crate::Result<()> {
    let known = MIGRATIONS.len() as i64;
    let found: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if found == known {
        return Ok(());
    }
    for (i, sql) in MIGRATIONS.iter().enumerate() {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let found: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if found > known {
            return Err(crate::StoreError::Newer { what: "the state database", found, known });
        }
        if found > i as i64 {
            continue;
        }
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_row_lookups_use_an_index() {
        let mut c = Connection::open_in_memory().expect("open");
        migrate(&mut c).expect("migrate");
        for (sql, index) in [
            ("SELECT count(*) FROM drafts WHERE run_id = 'r'", "drafts_by_run"),
            ("SELECT id FROM alert_deliveries WHERE slot = 'a|slack'", "alert_deliveries_slot"),
            ("SELECT id FROM alert_deliveries WHERE state = 'offering'", "alert_deliveries_pending"),
            (
                "SELECT id FROM alerts WHERE kind = 'approval' AND link = 'inbox/d' ORDER BY at DESC, rowid DESC LIMIT 1",
                "alerts_by_approval_link",
            ),
            ("SELECT id FROM drafts WHERE action = 'a' AND created_at >= '2026'", "drafts_by_action"),
            ("SELECT action FROM drafts WHERE automation_id = 'a' AND created_at >= '2026'", "drafts_by_automation"),
            ("SELECT subject FROM audit WHERE action IN ('run.tripped', 'run.flagged') AND at >= '2026'", "audit_by_action"),
            ("SELECT id FROM audit WHERE action >= 'definition.' AND action < 'definition/' ORDER BY at DESC", "audit_by_action"),
            (
                "SELECT kind, element, flag, at FROM friction WHERE kind IN ('click', 'key') AND at >= '2026' ORDER BY at, id",
                "friction_by_kind",
            ),
            (
                "SELECT automation_id, finished_at FROM runs WHERE kind = 'real' AND automation_id <> 'a' AND finished_at >= '2026' AND finished_at <= '2027'",
                "runs_by_finished",
            ),
            ("SELECT count(*) FROM runs WHERE kind = 'real' AND created_at >= '2026' AND created_at < '2027'", "runs_by_created"),
            ("SELECT created_at FROM runs WHERE kind = 'real' ORDER BY created_at LIMIT 1", "runs_by_created"),
            (
                "SELECT count(*) FROM drafts WHERE +status IN ('sent', 'drafted') AND decided_at IS NOT NULL AND decided_at >= '2026' AND decided_at < '2027'",
                "drafts_by_decided",
            ),
            ("SELECT sum(cost_usd) FROM spend WHERE cost_usd IS NOT NULL AND at >= '2026' AND at < '2027'", "spend_by_at"),
        ] {
            let plan: Vec<String> = c
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .expect("plan")
                .query_map([], |r| r.get::<_, String>(3))
                .expect("rows")
                .collect::<rusqlite::Result<_>>()
                .expect("collect");
            assert!(plan.iter().any(|p| p.contains(index)), "{sql}: {plan:?}");
        }
    }

    /// #90: a home from before pages keeps its drafts, and gains the `page` column and the `page_writes` table with the
    /// rule that a created page is recorded once per action.
    #[test]
    fn a_home_from_before_pages_gains_the_column_and_the_table_and_keeps_its_drafts() {
        let mut c = Connection::open_in_memory().expect("open");
        c.pragma_update(None, "foreign_keys", false).expect("no foreign keys: the draft's run is not the test");
        let before = 59;
        assert!(MIGRATIONS[before].contains("page_writes"), "migration 60 is the one for pages: renumber this test if it moves");
        for sql in &MIGRATIONS[..before] {
            c.execute_batch(sql).expect("older schema");
        }
        c.pragma_update(None, "user_version", before as i64).expect("version");
        assert!(c.prepare("SELECT page FROM drafts").is_err(), "no page column yet");
        c.execute(
            "INSERT INTO drafts (id, run_id, automation_id, action, body, policy, status, created_at) VALUES ('d', 'r', 'a', 'reply', 'hello', 'approve', 'pending', '2026-12-01T10:00:00Z')",
            [],
        )
        .expect("draft");
        migrate(&mut c).expect("migrates");
        migrate(&mut c).expect("again");
        let (body, page): (String, Option<String>) =
            c.query_row("SELECT body, page FROM drafts WHERE id = 'd'", [], |r| Ok((r.get(0)?, r.get(1)?))).expect("kept");
        assert_eq!((body.as_str(), page), ("hello", None));
        let row = "INSERT OR IGNORE INTO page_writes (draft_id, action, provider, page_id, created, at) VALUES (?1, 'notes', 'notion', 'P', ?2, '2026-12-01T10:00:00Z')";
        assert_eq!(c.execute(row, rusqlite::params!["d1", 1]).expect("recorded"), 1);
        assert_eq!(c.execute(row, rusqlite::params!["d2", 1]).expect("again"), 0, "a created page once per action");
        assert_eq!(c.execute(row, rusqlite::params!["d3", 0]).expect("a change"), 1, "a change to it is its own row");
        let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).expect("version");
        assert_eq!(v as usize, MIGRATIONS.len());
    }

    /// #89: a home from before imports (at migration 60, with pages) gains the hold table and keeps what it had.
    #[test]
    fn a_home_with_pages_gains_the_knowledge_hold_table_and_keeps_its_page_writes() {
        let mut c = Connection::open_in_memory().expect("open");
        c.pragma_update(None, "foreign_keys", false).expect("no foreign keys");
        let before = 60;
        assert!(MIGRATIONS[before].contains("knowledge_hold"), "migration 61 is the one for holds: renumber this test if it moves");
        for sql in &MIGRATIONS[..before] {
            c.execute_batch(sql).expect("older schema");
        }
        c.pragma_update(None, "user_version", before as i64).expect("version");
        c.execute(
            "INSERT INTO page_writes (draft_id, action, provider, page_id, created, at) VALUES ('d', 'notes', 'notion', 'P', 1, '2026-12-01T10:00:00Z')",
            [],
        )
        .expect("a page write");
        assert!(c.prepare("SELECT * FROM knowledge_hold").is_err(), "no hold table yet");
        migrate(&mut c).expect("migrates");
        migrate(&mut c).expect("again");
        let kept: i64 = c.query_row("SELECT count(*) FROM page_writes", [], |r| r.get(0)).expect("kept");
        assert_eq!(kept, 1);
        assert_eq!(
            c.execute("INSERT INTO knowledge_hold (knowledge_id, held_at) VALUES ('docs', '2026-12-01T10:00:00Z')", []).expect("held"),
            1
        );
        let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).expect("version");
        assert_eq!(v as usize, MIGRATIONS.len());
    }

    /// #88 mcr-7: a home that already holds the same machine-wide item twice keeps the earliest open one and migrates.
    #[test]
    fn homes_with_duplicate_blind_sweep_items_keep_the_earliest_and_migrate() {
        let mut c = Connection::open_in_memory().expect("open");
        for sql in &MIGRATIONS[..55] {
            c.execute_batch(sql).expect("older schema");
        }
        c.pragma_update(None, "user_version", 55).expect("version");
        let item = |id: &str, title: &str, status: &str| {
            c.execute(
                "INSERT INTO action_items (id, title, detail, priority, owner, status, tags, triage, created_at, updated_at)
                 VALUES (?1, ?2, '', 'required', 'me', ?3, '[]', '{}', '2026-12-01T10:00:00Z', '2026-12-01T10:00:00Z')",
                rusqlite::params![id, title, status],
            )
            .expect("item");
        };
        let t = "Could not check for processes runs left running";
        item("first", t, "open");
        item("second", t, "open");
        item("done", t, "done");
        item("other", "Something else", "open");
        migrate(&mut c).expect("migrates");
        let state = |id: &str| -> (String, Option<String>) {
            c.query_row("SELECT status, once_key FROM action_items WHERE id = ?", [id], |r| Ok((r.get(0)?, r.get(1)?))).expect("row")
        };
        assert_eq!(state("first"), ("open".into(), Some("blind-sweep".into())));
        assert_eq!(state("second"), ("dropped".into(), None), "a later duplicate is closed");
        assert_eq!(state("done"), ("done".into(), None));
        assert_eq!(state("other"), ("open".into(), None));
    }

    /// #88 review (runner3-1): a home migrated from 58 keeps the protection of a claim whose run was queued but never
    /// linked (the earlier version's best-effort link failed): it is not taken over, while a claim with no run still is.
    #[tokio::test]
    async fn a_home_from_58_keeps_the_one_retry_of_a_claim_whose_link_was_lost() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("state.db");
        {
            let c = Connection::open(&path).expect("open");
            for sql in &MIGRATIONS[..58] {
                c.execute_batch(sql).expect("older schema");
            }
            c.pragma_update(None, "user_version", 58).expect("version");
            for run in ["lost-link", "no-run", "linked", "with-auto", "with-rerun"] {
                c.execute("INSERT INTO manual_retries (run_id, claimed_at) VALUES (?1, '2026-12-01T10:00:00Z')", [run]).expect("claim");
            }
            c.execute("UPDATE manual_retries SET new_run_id = 'r-linked' WHERE run_id = 'linked'", []).expect("link");
            for id in ["r-lost", "r-auto", "r-rerun", "r-mine-a", "r-mine-b"] {
                c.execute(
                    "INSERT INTO runs (id, automation_id, trigger, title, status, closure, inputs, findings, created_at, context)
                     VALUES (?1, 'a', 'retry', 't', 'done', 'none', '{}', '[]', '2026-12-01T10:00:00Z', ?2)",
                    rusqlite::params![id, if id == "r-rerun" { r#"{"rerun_of":"with-rerun"}"# } else { "{}" }],
                )
                .expect("run");
            }
            let retry = |of: &str| format!(r#"{{"retry_of":"{of}","trigger":"retry"}}"#);
            for (id, at, actor, subject, detail) in [
                ("a1", "2026-12-01T10:00:01Z", "me", "run:r-lost", retry("lost-link")),
                ("a2", "2026-12-01T10:00:01Z", "me", "run:r-other", r#"{"retry_of":null}"#.to_string()),
                ("a3", "2026-12-01T10:00:01Z", "me", "run:r-bad", "not json".to_string()),
                // An automatic retry and a focused re-run of the same runs, queued first: not the claims' runs.
                ("a4", "2026-12-01T09:59:00Z", "hangar", "run:r-auto", retry("with-auto")),
                ("a5", "2026-12-01T10:00:00Z", "me", "run:r-rerun", retry("with-rerun")),
                ("a6", "2026-12-01T10:00:02Z", "me", "run:r-mine-a", retry("with-auto")),
                ("a7", "2026-12-01T10:00:03Z", "me", "run:r-mine-b", retry("with-rerun")),
            ] {
                c.execute(
                    "INSERT INTO audit (id, at, actor, action, subject, detail) VALUES (?1, ?2, ?3, 'run.queued', ?4, ?5)",
                    rusqlite::params![id, at, actor, subject, detail],
                )
                .expect("audit");
            }
        }
        let s = crate::Store::open(&path).expect("migrates");
        let later = chrono::DateTime::parse_from_rfc3339("2026-12-26T10:00:00Z").expect("time").with_timezone(&chrono::Utc);
        assert!(!s.claim_manual_retry("lost-link", "t", later).await.expect("claim"), "its run was queued: never taken over");
        assert!(!s.claim_manual_retry("linked", "t", later).await.expect("claim"), "a linked claim stays so");
        assert!(s.claim_manual_retry("no-run", "t", later).await.expect("claim"), "a claim with no run is still taken over");
        // Linked to the owner's own Retry, not to the automatic retry or the focused re-run of the same run.
        assert!(!s.claim_manual_retry("with-auto", "t", later).await.expect("claim"));
        assert!(!s.claim_manual_retry("with-rerun", "t", later).await.expect("claim"));
        let linked = |run: &str| -> Option<String> {
            Connection::open(&path)
                .expect("open")
                .query_row("SELECT new_run_id FROM manual_retries WHERE run_id = ?1", [run], |r| r.get(0))
                .expect("row")
        };
        assert_eq!(linked("lost-link").as_deref(), Some("r-lost"));
        assert_eq!(linked("with-auto").as_deref(), Some("r-mine-a"));
        assert_eq!(linked("with-rerun").as_deref(), Some("r-mine-b"));
    }

    /// #88 review (rest4-1): a claim with no run of its own, whose run had an automatic retry and a re-run, stays open to
    /// a take-over.
    #[tokio::test]
    async fn a_home_from_58_does_not_link_a_lost_claim_to_an_automatic_retry_or_a_rerun() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("state.db");
        {
            let c = Connection::open(&path).expect("open");
            for sql in &MIGRATIONS[..58] {
                c.execute_batch(sql).expect("older schema");
            }
            c.pragma_update(None, "user_version", 58).expect("version");
            c.execute("INSERT INTO manual_retries (run_id, claimed_at) VALUES ('x', '2026-12-01T10:00:00Z')", []).expect("claim");
            for (id, ctx) in [("auto", "{}"), ("rerun", r#"{"rerun_of":"x"}"#)] {
                c.execute(
                    "INSERT INTO runs (id, automation_id, trigger, title, status, closure, inputs, findings, created_at, context)
                     VALUES (?1, 'a', 'retry', 't', 'done', 'none', '{}', '[]', '2026-12-01T10:00:00Z', ?2)",
                    rusqlite::params![id, ctx],
                )
                .expect("run");
            }
            for (id, at, actor, run) in [("a1", "2026-12-01T09:59:00Z", "hangar", "auto"), ("a2", "2026-12-01T10:00:01Z", "me", "rerun")] {
                c.execute(
                    "INSERT INTO audit (id, at, actor, action, subject, detail) VALUES (?1, ?2, ?3, 'run.queued', ?4, '{\"retry_of\":\"x\",\"trigger\":\"retry\"}')",
                    rusqlite::params![id, at, actor, format!("run:{run}")],
                )
                .expect("audit");
            }
        }
        let s = crate::Store::open(&path).expect("migrates");
        let later = chrono::DateTime::parse_from_rfc3339("2026-12-26T10:00:00Z").expect("time").with_timezone(&chrono::Utc);
        assert!(s.claim_manual_retry("x", "t", later).await.expect("claim"), "no run of the claim: taken over");
    }

    #[test]
    fn migrating_twice_is_a_no_op() {
        let mut c = Connection::open_in_memory().expect("open");
        migrate(&mut c).expect("first");
        migrate(&mut c).expect("second");
        let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).expect("version");
        assert_eq!(v as usize, MIGRATIONS.len());
    }

    #[test]
    fn old_runs_get_their_kind_from_the_signals_there_were() {
        let mut c = Connection::open_in_memory().expect("open");
        for sql in &MIGRATIONS[..40] {
            c.execute_batch(sql).expect("older schema");
        }
        c.pragma_update(None, "user_version", 40).expect("version");
        let run = |id: &str, automation: &str, set: Option<&str>| {
            c.execute(
                "INSERT INTO runs (id, automation_id, trigger, title, status, closure, inputs, findings, created_at, eval_set)
                 VALUES (?1, ?2, 'manual', 't', 'succeeded', 'open', '{}', '[]', '2026-11-30T10:00:00Z', ?3)",
                rusqlite::params![id, automation, set],
            )
            .expect("run");
        };
        run("plain", "vote", None);
        // A real run whose automation is named like an example is still a real run: no set, so no signal.
        run("named", "example-review", None);
        run("eval", "vote", Some("set-1"));
        run("shadow", "vote", Some("example-9"));
        run("trial", "vote", Some("trial:t1"));
        // The prefixes are matched exactly: case and position matter.
        run("shout", "vote", Some("EXAMPLE-9"));
        run("inside", "vote", Some("my-example-9"));
        migrate(&mut c).expect("migrates");
        migrate(&mut c).expect("again");
        let kinds: Vec<(String, String)> = c
            .prepare("SELECT id, kind FROM runs ORDER BY id")
            .expect("prepare")
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .expect("query")
            .collect::<rusqlite::Result<_>>()
            .expect("rows");
        let kinds: Vec<(&str, &str)> = kinds.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        assert_eq!(
            kinds,
            [
                ("eval", "eval"),
                ("inside", "eval"),
                ("named", "real"),
                ("plain", "real"),
                ("shadow", "shadow"),
                ("shout", "eval"),
                ("trial", "trial")
            ]
        );
    }

    #[test]
    fn events_seen_before_outcomes_are_marked_seeded() {
        let mut c = Connection::open_in_memory().expect("open");
        for sql in &MIGRATIONS[..31] {
            c.execute_batch(sql).expect("older schema");
        }
        c.pragma_update(None, "user_version", 31).expect("version");
        c.execute("INSERT INTO seen_events (automation_id, event_id, seen_at) VALUES ('vote', 'old', '2026-11-30T10:00:00Z')", [])
            .expect("row");
        migrate(&mut c).expect("migrates");
        let o: String = c.query_row("SELECT outcome FROM seen_events WHERE event_id = 'old'", [], |r| r.get(0)).expect("outcome");
        assert_eq!(o, "seeded");
    }

    #[test]
    fn stored_owner_claude_becomes_agent_everywhere_it_is_kept() {
        let mut c = Connection::open_in_memory().expect("open");
        for sql in &MIGRATIONS[..32] {
            c.execute_batch(sql).expect("older schema");
        }
        c.pragma_update(None, "user_version", 32).expect("version");
        let item = |id: &str, owner: &str, triage: &str| {
            c.execute(
                "INSERT INTO action_items (id, title, detail, priority, owner, status, tags, triage, created_at, updated_at)
                 VALUES (?1, 't', '', 'optional', ?2, 'open', '[]', ?3, '2026-11-30T10:00:00Z', '2026-11-30T10:00:00Z')",
                rusqlite::params![id, owner, triage],
            )
            .expect("item");
        };
        item("a", "claude", r#"{"state":"done","set_owner":"claude","set_priority":"optional"}"#);
        item("b", "me", r#"{"state":"done","set_owner":"me"}"#);
        item("c", "someone", r#"{"state":"none"}"#);
        // A value that is not JSON is left as it is, and does not stop the migration.
        item("d", "claude", "not json");
        let fix = |id: &str, field: &str, set: &str, yours: &str| {
            c.execute(
                "INSERT INTO triage_corrections (item_id, field, claude, yours, at) VALUES (?1, ?2, ?3, ?4, '2026-11-30T10:00:00Z')",
                rusqlite::params![id, field, set, yours],
            )
            .expect("correction");
        };
        fix("a", "owner", "claude", "me");
        fix("b", "owner", "me", "claude");
        fix("c", "priority", "required", "optional");
        migrate(&mut c).expect("migrates");
        migrate(&mut c).expect("again");
        let q = |sql: &str| -> Vec<String> {
            c.prepare(sql).expect("prepare").query_map([], |r| r.get(0)).expect("query").collect::<rusqlite::Result<_>>().expect("rows")
        };
        assert_eq!(q("SELECT owner FROM action_items ORDER BY id"), ["agent", "me", "someone", "agent"]);
        assert_eq!(q("SELECT triage FROM action_items WHERE id = 'd'"), ["not json"]);
        assert_eq!(q("SELECT json_extract(triage, '$.set_owner') FROM action_items WHERE id = 'a'"), ["agent"]);
        assert_eq!(q("SELECT json_extract(triage, '$.set_priority') FROM action_items WHERE id = 'a'"), ["optional"]);
        assert_eq!(q("SELECT json_extract(triage, '$.set_owner') FROM action_items WHERE id = 'b'"), ["me"]);
        assert_eq!(
            q("SELECT claude || '>' || yours FROM triage_corrections ORDER BY item_id"),
            ["agent>me", "me>agent", "required>optional"]
        );
    }

    /// A home from before #63 may hold what the new unique indexes forbid. The migration keeps the earliest of
    /// each and does not fail.
    #[test]
    fn homes_with_duplicate_once_rows_keep_the_earliest_and_migrate() {
        let mut c = Connection::open_in_memory().expect("open");
        for sql in &MIGRATIONS[..41] {
            c.execute_batch(sql).expect("older schema");
        }
        c.pragma_update(None, "user_version", 41).expect("version");
        let fr = |id: i64, kind: &str, entity: Option<&str>| {
            c.execute(
                "INSERT INTO friction (id, session, kind, entity, mono_ms, at) VALUES (?1, 's', ?2, ?3, 0, '2026-12-01T10:00:00.000Z')",
                rusqlite::params![id, kind, entity],
            )
            .expect("friction");
        };
        fr(1, "new.enabled", Some("a"));
        fr(2, "new.enabled", Some("a"));
        fr(3, "new.enabled", Some("b"));
        fr(4, "setup.first_good_try", None);
        fr(5, "setup.first_good_try", None);
        fr(6, "setup.first_good_run", None);
        fr(7, "click", Some("a"));
        fr(8, "click", Some("a"));
        let offer = |id: &str, draft: &str, channel: &str, created: &str, state: &str| {
            c.execute(
                "INSERT INTO remote_offers (id, draft_id, channel, text_hash, chat, message_ref, created_at, expires_at, state)
                 VALUES (?1, ?2, ?3, 'h', 'c', '1', ?4, '2999-01-01T00:00:00Z', ?5)",
                rusqlite::params![id, draft, channel, created, state],
            )
            .expect("offer");
            for verb in ["approve", "reject"] {
                c.execute(
                    "INSERT INTO remote_tokens (token_hash, offer_id, verb) VALUES (?1, ?2, ?3)",
                    rusqlite::params![format!("{id}{verb}"), id, verb],
                )
                .expect("token");
            }
        };
        offer("late", "d1", "telegram", "2026-12-01T10:05:00Z", "open");
        offer("early", "d1", "telegram", "2026-12-01T10:00:00Z", "open");
        offer("tied", "d1", "telegram", "2026-12-01T10:00:00Z", "open");
        offer("other", "d1", "slack", "2026-12-01T10:07:00Z", "open");
        offer("done", "d1", "telegram", "2026-12-01T09:00:00Z", "closed");
        migrate(&mut c).expect("migrates");
        migrate(&mut c).expect("again");
        let q = |sql: &str| -> Vec<String> {
            c.prepare(sql).expect("prepare").query_map([], |r| r.get(0)).expect("query").collect::<rusqlite::Result<_>>().expect("rows")
        };
        assert_eq!(q("SELECT CAST(id AS TEXT) FROM friction ORDER BY id"), ["1", "3", "4", "6", "7", "8"]);
        assert_eq!(q("SELECT id FROM remote_offers WHERE state = 'open' ORDER BY id"), ["early", "other"]);
        assert_eq!(q("SELECT id FROM remote_offers WHERE state = 'closed' ORDER BY id"), ["done", "late", "tied"]);
        assert_eq!(
            q("SELECT offer_id FROM remote_tokens WHERE used_at IS NULL ORDER BY token_hash"),
            ["done", "done", "early", "early", "other", "other"]
        );
        assert_eq!(q("SELECT CAST(count(*) AS TEXT) FROM remote_tokens"), ["10"], "no token was lost");
        assert_eq!(q("SELECT DISTINCT config FROM remote_offers"), ["unknown"], "old offers match no real configuration");
        // And the rules now hold.
        assert!(
            c.execute("INSERT INTO friction (session, kind, entity, mono_ms, at) VALUES ('s', 'new.enabled', 'a', 0, 'x')", []).is_err()
        );
        assert!(c.execute("INSERT INTO friction (session, kind, mono_ms, at) VALUES ('s', 'setup.first_good_try', 0, 'x')", []).is_err());
        assert!(
            c.execute(
                "INSERT INTO remote_offers (id, draft_id, channel, text_hash, chat, message_ref, created_at, expires_at, state)
                 VALUES ('n', 'd1', 'telegram', 'h', 'c', '', 'x', 'y', 'open')",
                []
            )
            .is_err()
        );
    }

    #[test]
    fn past_runs_are_imported_into_the_spend_ledger_once() {
        let mut c = Connection::open_in_memory().expect("open");
        for sql in &MIGRATIONS[..12] {
            c.execute_batch(sql).expect("older schema");
        }
        c.pragma_update(None, "user_version", 12).expect("version");
        let run = |id: &str, status: &str, cost: Option<f64>, started: bool| {
            c.execute(
                "INSERT INTO runs (id, automation_id, trigger, title, status, closure, inputs, findings, cost_usd, created_at, started_at, agent)
                 VALUES (?1, 'vote', 'manual', 't', ?2, 'open', '{}', '[]', ?3, '2026-11-30T10:00:00Z', ?4, 'claude')",
                rusqlite::params![id, status, cost, started.then_some("2026-11-30T10:00:01Z")],
            )
            .expect("run");
        };
        run("r1", "succeeded", Some(1.25), true);
        run("r2", "failed", None, true);
        run("r3", "blocked", None, false);
        migrate(&mut c).expect("migrates");
        migrate(&mut c).expect("again");
        let rows: Vec<(String, String, String, Option<f64>)> = c
            .prepare("SELECT run_id, period, status, cost_usd FROM spend ORDER BY run_id")
            .expect("prepare")
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .expect("query")
            .collect::<rusqlite::Result<_>>()
            .expect("rows");
        assert_eq!(
            rows,
            [("r1".into(), "2026-11".into(), "done".into(), Some(1.25)), ("r2".into(), "2026-11".into(), "unknown".into(), None)],
            "a run that never started cost nothing"
        );
    }

    /// Migration 54 (#68) on a home that holds every state the two tables could be in: nothing held is dropped, nothing that
    /// went is made to go again (no row becomes one that a pass would send), and running the data half again changes nothing.
    #[test]
    fn the_one_record_is_backfilled_from_every_old_state_without_losing_or_resending() {
        let mut c = Connection::open_in_memory().expect("open");
        for sql in &MIGRATIONS[..53] {
            c.execute_batch(sql).expect("older schema");
        }
        c.pragma_update(None, "user_version", 53).expect("version");
        let alert = |id: &str, draft: &str| {
            c.execute(
                "INSERT INTO alerts (id, at, kind, automation, link, text, sent_to) VALUES (?1, '2026-12-20T10:00:00.000+00:00', 'approval', 'x', ?2, 't', 'telegram')",
                rusqlite::params![id, format!("inbox/{draft}")],
            )
            .expect("alert");
        };
        let delivery = |id: &str, alert_id: &str, state: &str, at: &str, batch: Option<&str>| {
            c.execute(
                "INSERT INTO alert_deliveries (id, alert_id, channel, kind, state, attempts, code, at, automation, batch, held_as)
                 VALUES (?1, ?2, 'telegram', 'approval', ?3, 1, 200, ?4, 'x', ?5, CASE WHEN ?3 IN ('digest', 'quiet', 'low') THEN ?3 END)",
                rusqlite::params![id, alert_id, state, at, batch],
            )
            .expect("delivery");
        };
        let offer = |id: &str, draft: &str, message: &str, state: &str, via: Option<&str>| {
            c.execute(
                "INSERT INTO remote_offers (id, draft_id, channel, text_hash, chat, message_ref, created_at, expires_at, state, decided_via)
                 VALUES (?1, ?2, 'telegram', 'h', 'c', ?3, '2026-12-20T10:05:00.000+00:00', '2999-01-01T00:00:00Z', ?4, ?5)",
                rusqlite::params![id, draft, message, state, via],
            )
            .expect("offer");
            c.execute(
                "INSERT INTO remote_tokens (token_hash, offer_id, verb) VALUES (?1, ?2, 'approve')",
                rusqlite::params![format!("t-{id}"), id],
            )
            .expect("token");
        };
        let t = |m: i32| format!("2026-12-20T10:{m:02}:00.000+00:00");
        for (a, d) in [
            ("a1", "d1"),
            ("a2", "d2"),
            ("a3", "d3"),
            ("a4", "d4"),
            ("a5", "d5"),
            ("a6", "d6"),
            ("a7", "d7"),
            ("a8", "d8"),
            ("a9", "d9"),
            ("a10", "d10"),
            ("a11", "d11"),
            ("a12", "d12"),
            ("a13", "d13"),
            ("a14", "d14"),
        ] {
            alert(a, d);
        }
        delivery("r1", "a1", "pending", &t(1), None);
        delivery("r2", "a2", "quiet", &t(1), None);
        delivery("r3", "a3", "digest", &t(1), None);
        delivery("r4", "a4", "digesting", &t(1), Some("day:b"));
        delivery("r5a", "a5", "promoted", &t(1), None);
        delivery("r5b", "a5", "sent", &t(2), None);
        delivery("r6", "a6", "sent", &t(1), None);
        delivery("r7", "a7", "dropped", &t(1), None);
        delivery("r8a", "a8", "quiet", &t(1), None);
        delivery("r8b", "a8", "pending", &t(2), None);
        delivery("r12", "a12", "dropped", &t(1), None); // its channel was removed, then an unposted claim was left on it
        delivery("r13a", "a13", "dropped", &t(1), None); // an older dropped twin of a plain message that went
        delivery("r13b", "a13", "sent", &t(2), None);
        delivery("r14", "a14", "dropped", &t(1), None); // dropped, but its offer was posted (and has closed)
        offer("o9", "d9", "m9", "open", None); // an open posted offer, no row
        offer("o10", "d10", "", "open", None); // a claim whose holder never posted, no row
        offer("o6", "d6", "m6", "closed", Some("telegram")); // decided in the chat, its row was sent
        offer("o11", "d11", "m11", "closed", None); // expired
        offer("o3", "d3", "m3", "open", None); // posted while its row waits in the digest
        offer("o2", "d2", "", "open", None); // an unposted claim beside a held row
        offer("otest", "test-1", "mt", "open", None); // the setup test: no alert, no row
        offer("otest2", "test-2", "", "open", None); // an unposted test offer: not a claim of anything
        offer("odesk", "d15", "", "open", None); // an unposted desktop offer: its own buttons, not a row
        c.execute("UPDATE remote_offers SET channel = 'desktop' WHERE id = 'odesk'", []).expect("desktop");
        offer("o12", "d12", "", "open", None); // a claim left over a dropped row: the plain message it owed is still owed
        offer("o13", "d13", "", "open", None); // a claim over a row that went: nothing was owed
        offer("o14", "d14", "m14", "closed", None); // a posted offer over a dropped row: it was told
        let q = |c: &Connection, sql: &str| -> Vec<String> {
            c.prepare(sql).expect("prepare").query_map([], |r| r.get(0)).expect("query").collect::<rusqlite::Result<_>>().expect("rows")
        };
        migrate(&mut c).expect("migrates");
        let states = |c: &Connection| {
            q(c, "SELECT alert_id || ' ' || id || ' ' || state || ' ' || ifnull(offer_id, '-') FROM alert_deliveries ORDER BY alert_id, id")
        };
        let got = states(&c);
        assert_eq!(
            got,
            [
                "a1 r1 pending -",          // an unsettled plain send: the start or the sweep sends it, as before
                "a10 n68-o10 offering o10", // the claim whose holder never posted: the sweep finishes it
                "a11 n68-o11 offered o11",  // an expired offer was delivered
                "a12 r12 offering o12",     // dropped, with a claim that never posted: the sweep sends what the old one would have
                "a13 r13a dropped -",       // two non-promoted rows: the slot is the newer, sent one; the dropped twin stays dropped
                "a13 r13b sent -",
                "a14 r14 offered o14", // a dropped row whose offer was posted was told by it
                "a2 r2 quiet -",       // held stays held (its unposted claim is closed, the row is what waits)
                "a3 r3 digest o3",     // held stays held; its posted offer is recorded, and it is told by it
                "a4 r4 digesting -",   // claimed by a stopped process: reset at start
                "a5 r5a promoted -",   // superseded: the twin carries the notification
                "a5 r5b sent -",
                "a6 r6 offered o6", // sent, and the offer that came after it: never offered again
                "a7 r7 dropped -",
                "a8 r8a promoted -", // held, but its twin was already being sent: not released a second time
                "a8 r8b pending -",
                "a9 n68-o9 offered o9", // a posted open offer is the alert's notification
            ]
        );
        // Nothing waiting was dropped and nothing already sent became sendable.
        assert_eq!(q(&c, "SELECT id FROM alert_deliveries WHERE state IN ('pending', 'digesting') ORDER BY id"), ["r1", "r4", "r8b"]);
        assert_eq!(q(&c, "SELECT id FROM alert_deliveries WHERE state IN ('digest', 'low', 'quiet') ORDER BY id"), ["r2", "r3"]);
        assert_eq!(
            q(&c, "SELECT id FROM alert_deliveries WHERE slot IS NULL ORDER BY id"),
            ["r13a", "r5a", "r8a"],
            "one slot per alert and channel"
        );
        assert_eq!(q(&c, "SELECT id FROM alert_deliveries WHERE holder IS NOT NULL ORDER BY id"), ["n68-o10", "r1", "r12", "r4", "r8b"]);
        assert_eq!(
            q(&c, "SELECT id FROM alert_deliveries WHERE state = 'offering' ORDER BY id"),
            ["n68-o10", "r12"],
            "only a dropped row with an open unposted offer became a claim"
        );
        assert_eq!(
            q(&c, "SELECT id FROM remote_offers WHERE state = 'open' ORDER BY id"),
            ["o10", "o12", "o3", "o9", "odesk", "otest", "otest2"],
            "the unposted claim beside a held row (and over a row that went) is closed; a desktop or test offer is left as it was"
        );
        assert_eq!(
            q(&c, "SELECT offer_id FROM remote_tokens WHERE used_at IS NOT NULL ORDER BY offer_id"),
            ["o13", "o2"],
            "only the closed claims' tokens died; an open or decided offer's tokens are as they were"
        );
        assert_eq!(q(&c, "SELECT CAST(count(*) AS TEXT) FROM alert_deliveries_pre68"), ["14"], "the copy is of the old table");
        assert_eq!(q(&c, "SELECT CAST(count(*) AS TEXT) FROM remote_offers_pre68"), ["12"]);
        // The data half again: no further effect.
        let data = MIGRATIONS[53].split("-- BACKFILL 54").nth(1).expect("the data half is marked");
        c.execute_batch(&format!("-- {data}")).expect("again");
        assert_eq!(states(&c), got);
        assert_eq!(q(&c, "SELECT CAST(count(*) AS TEXT) FROM alert_deliveries_pre68"), ["14"], "the copy is made once");
        // And a second claim of a slot is refused by the database.
        assert!(c
            .execute("INSERT INTO alert_deliveries (id, alert_id, channel, kind, state, at, slot) VALUES ('z', 'a6', 'telegram', 'approval', 'pending', 'x', 'a6|telegram')", [])
            .is_err());
    }

    /// A database one migration behind, in a file.
    fn one_behind(path: &std::path::Path) -> usize {
        let last = MIGRATIONS.len() - 1;
        let c = Connection::open(path).expect("open");
        for sql in &MIGRATIONS[..last] {
            c.execute_batch(sql).expect("older schema");
        }
        c.pragma_update(None, "user_version", last as i64).expect("version");
        last
    }

    #[test]
    fn two_processes_opening_an_old_database_at_once_both_get_it_migrated() {
        let dir = tempfile::tempdir().expect("dir");
        for round in 0..20 {
            let path = dir.path().join(format!("h{round}.db"));
            one_behind(&path);
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let opens: Vec<_> = (0..2)
                .map(|_| {
                    let (path, barrier) = (path.clone(), barrier.clone());
                    std::thread::spawn(move || {
                        let mut c = Connection::open(path).expect("open");
                        c.pragma_update(None, "busy_timeout", 5000).expect("timeout");
                        barrier.wait();
                        migrate(&mut c).map_err(|e| e.to_string())
                    })
                })
                .collect();
            for o in opens {
                assert_eq!(o.join().expect("thread"), Ok(()), "round {round}: the second opener finds the migration done");
            }
            let c = Connection::open(&path).expect("open");
            let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).expect("version");
            assert_eq!(v, MIGRATIONS.len() as i64);
        }
    }

    #[test]
    fn a_database_from_a_newer_hangar_is_refused_and_left_alone() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("hangar.db");
        crate::Store::open(&path).expect("current");
        let newer = MIGRATIONS.len() as i64 + 1;
        Connection::open(&path).expect("open").pragma_update(None, "user_version", newer).expect("version");
        let err = crate::Store::open(&path).expect_err("refused").to_string();
        assert!(err.contains("newer Hangar") && err.contains(&format!("schema {newer}")), "{err}");
        let v: i64 = Connection::open(&path).expect("open").query_row("PRAGMA user_version", [], |r| r.get(0)).expect("version");
        assert_eq!(v, newer, "its version is not touched");
    }
}
