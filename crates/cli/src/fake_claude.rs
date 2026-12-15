//! `hangar fake-claude`: a stand-in for `claude -p` that speaks its
//! stream-json protocol offline, for `hangar test` and the UI walkthrough.
//!
//! Hangar runs it exactly like Claude Code: flags as arguments, the prompt on
//! stdin, one JSON event per line on stdout, ending with a `result` event that
//! carries `structured_output`. The answer depends on words in the prompt, so a
//! demo home gets the same runs every time and nothing costs money. Never used
//! by real automations.
//!
//! Scenarios, first match wins:
//!
//! | prompt contains | outcome |
//! |---|---|
//! | (`--tools ""`) | a triage suggestion |
//! | `3.2.0rc2` | keeps running until cancelled |
//! | `uv workspaces` | fails: budget reached |
//! | `SubDAG` | findings, two items, two drafts, a denied tool |
//! | `[RESULT]` | the vote passed |
//! | `Re: [VOTE]` | a follow-up with an item for Claude |
//! | `[VOTE]` | +1 drafted |
//! | anything else | a short success |

use std::io::{BufWriter, Read, Write};
use std::time::Duration;

use chrono::{Days, Local};
use serde_json::{Value, json};

/// A due date `offset` days from today, as the result contract wants it.
fn day(offset: u64) -> String {
    (Local::now().date_naive() + Days::new(offset)).to_string()
}

struct Stream<W: Write>(W);

impl<W: Write> Stream<W> {
    fn emit(&mut self, event: Value) -> std::io::Result<()> {
        writeln!(self.0, "{event}")?;
        self.0.flush()
    }
    fn say(&mut self, text: &str) -> std::io::Result<()> {
        self.emit(json!({ "type": "assistant", "message": { "content": [{ "type": "text", "text": text }] } }))
    }
    fn tool(&mut self, name: &str, input: Value) -> std::io::Result<()> {
        self.emit(json!({ "type": "assistant", "message": { "content": [{ "type": "tool_use", "name": name, "input": input }] } }))
    }
    fn result(&mut self, text: &str, is_error: bool) -> std::io::Result<()> {
        self.emit(json!({ "type": "user", "message": { "content": [{ "type": "tool_result", "is_error": is_error, "content": text }] } }))
    }
    fn finish(&mut self, output: Value, cost: f64, turns: u32, subtype: &str, denials: &[&str]) -> std::io::Result<()> {
        self.emit(json!({
            "type": "result", "subtype": subtype, "is_error": subtype != "success", "num_turns": turns,
            "result": "done", "total_cost_usd": cost, "structured_output": output,
            "permission_denials": denials.iter().map(|d| json!({ "tool_name": d })).collect::<Vec<_>>(),
        }))
    }
}

fn empty_result(summary: &str) -> Value {
    json!({ "summary": summary, "outcome": "ok", "findings": [], "action_items": [], "drafts": [] })
}

/// Run as `claude -p …`: read the prompt, answer the matching scenario.
pub fn run(args: &[String]) -> std::io::Result<()> {
    let mut prompt = String::new();
    std::io::stdin().read_to_string(&mut prompt)?;
    let mut s = Stream(BufWriter::new(std::io::stdout().lock()));

    if args.windows(2).any(|w| w[0] == "--tools" && w[1].is_empty()) {
        let release = prompt.to_lowercase().contains("release manager");
        return s.finish(
            json!({
                "priority": if release { "recommended" } else { "optional" },
                "owner": "me",
                "tags": if release { vec!["lumen"] } else { vec![] },
                "how": if release { Some("Reply on the vote thread, or ping them on Slack with the PR link.") } else { None },
                "prompt": null,
                "rationale": if release { "It is a message only you can send, and it unblocks the release." } else { "A personal reminder; nothing depends on it." },
                "confidence": 0.85,
            }),
            0.004,
            1,
            "success",
            &[],
        );
    }

    s.emit(json!({ "type": "system", "subtype": "init", "model": "claude-opus-5-5", "tools": ["Read", "Grep", "Glob", "Bash", "Skill", "WebFetch"] }))?;

    if prompt.contains("3.2.0rc2") {
        s.say("I'll verify 3.2.0rc2 with the rc-verification skill, starting with signatures and checksums.")?;
        s.tool("Skill", json!({ "skill": "rc-verification" }))?;
        s.tool("Bash", json!({ "command": "svn co https://dist.example.org/repos/dist/dev/lumen/3.2.0rc2 rc" }))?;
        s.result("A    rc/example_lumen-3.2.0rc2.tar.gz\nA    rc/example_lumen-3.2.0rc2.tar.gz.asc\nChecked out revision 78211.", false)?;
        s.tool("Bash", json!({ "command": "gpg --verify rc/example_lumen-3.2.0rc2.tar.gz.asc" }))?;
        s.result("gpg: Good signature from \"Release Manager <rm@example.org>\" [full]", false)?;
        s.say("Signatures and checksums are good for all 14 artefacts. Next: licences with RAT.")?;
        s.tool("Bash", json!({ "command": "java -jar rat-0.16.1.jar -d rc/src" }))?;
        // Stay "running" until Hangar cancels the run or stops.
        std::thread::sleep(Duration::from_secs(3600));
        return s.finish(empty_result("Interrupted."), 0.92, 14, "success", &[]);
    }

    if prompt.contains("uv workspaces") {
        s.say("I'll read the proposal and try the migration on a scratch branch.")?;
        s.tool("Skill", json!({ "skill": "summarize-thread" }))?;
        s.tool("Bash", json!({ "command": "git -C ~/lumen log --oneline -5 -- pyproject.toml" }))?;
        s.result("4f1c2a9 Move providers to uv workspace members\n…", false)?;
        return s.finish(Value::Null, 6.0, 48, "error_max_budget_usd", &[]);
    }

    if prompt.contains("SubDAG") {
        s.say("I'll read the thread and the PR, then compare the proposal with the TaskGroup docs.")?;
        s.tool("Skill", json!({ "skill": "summarize-thread" }))?;
        s.tool("WebFetch", json!({ "url": "https://lists.example.org/thread/k2m-subdag" }))?;
        s.tool("Grep", json!({ "pattern": "SubDagOperator" }))?;
        s.result("lumen-core/src/lumen/operators/subdag.py\ntests/system/example_subdag_operator.py", false)?;
        s.tool("Bash", json!({ "command": "gh pr checkout 4711" }))?;
        s.result("Permission denied: Bash(gh pr checkout 4711) is not allowed for this automation.", true)?;
        return s.finish(
            json!({
                "summary": "The proposal deprecates SubDAGs in 3.3 and removes them in 4.0. Consensus so far is positive (4 × +1, no objections). Two gaps: the warning does not name the TaskGroup equivalent per argument, and the new check misses positional calls.\n\nDrafted a reply for the list and a review comment on #4711.",
                "outcome": "findings",
                "findings": [
                    { "title": "Positional SubDagOperator calls pass the check", "severity": "issue", "detail": "deprecated_args only inspects keyword arguments" },
                    { "title": "Three system tests still use SubDAGs", "severity": "info", "detail": "listed in the reply" },
                ],
                "action_items": [
                    { "title": "Reply on the SubDAG deprecation thread", "priority": "recommended", "owner": "me", "tags": ["lumen", "discuss"], "due": day(2),
                      "detail": "The proposal touches the TaskGroup docs you maintain.", "how": "Approve or edit the drafted reply in the inbox, then send it from your mail client." },
                    { "title": "Check the three system tests that still use SubDAGs", "priority": "optional", "owner": "claude", "tags": ["lumen"],
                      "prompt": "In ~/lumen, find the system tests that still use SubDagOperator and propose TaskGroup rewrites as a draft PR description." },
                ],
                "drafts": [
                    { "action": "dev-list-reply", "subject": "Re: [DISCUSS] Deprecate the SubDAG compatibility layer",
                      "body": "Thanks for writing this up.\n\nI'm +1 on deprecating the SubDAG compatibility layer in 3.3 and removing it in 4.0, with two asks:\n\n1. The deprecation warning should name the TaskGroup equivalent for each SubDagOperator argument, so the migration is mechanical.\n2. Ruff's AIR rules should flag it, like the other 3.x removals.\n\nThree system tests still use SubDAGs (listed in the PR). Happy to take those.",
                      "rationale": "You asked to weigh in on deprecations in your areas. The proposal affects the TaskGroup docs you maintain." },
                    { "action": "github-comment", "target": "example/lumen#4711", "subject": "Comment on example/lumen#4711",
                      "body": "The new `deprecated_args` check misses positional arguments: `SubDagOperator(\"name\", dag)` passes it. A test with a positional call would catch it.",
                      "rationale": "The PR adds the deprecation check; a positional call slips through. A short review comment is enough." },
                ],
            }),
            1.84,
            31,
            "success",
            &["Bash"],
        );
    }

    if prompt.contains("[RESULT]") {
        s.say("The vote passed; nothing left to do on this thread.")?;
        return s.finish(empty_result("Vote passed (5 binding +1). Case closed."), 0.08, 3, "success", &[]);
    }

    if prompt.contains("Re: [VOTE]") {
        s.say("The release manager asked about the NOTICE file. I'll check it and draft an answer.")?;
        s.tool("Grep", json!({ "pattern": "NOTICE" }))?;
        return s.finish(
            json!({
                "summary": "The release manager asked whether the NOTICE change is complete. One entry is missing; drafted an answer and an item to open the PR.",
                "outcome": "findings",
                "findings": [{ "title": "NOTICE misses the bundled licence of jsonpath-ng", "severity": "issue", "detail": "not a release blocker" }],
                "action_items": [{ "title": "Open a follow-up PR adding the missing NOTICE entry", "priority": "recommended", "owner": "claude", "tags": ["lumen"],
                    "prompt": "In ~/lumen, add the missing NOTICE entry for jsonpath-ng and open a PR against main titled 'Add jsonpath-ng to NOTICE'." }],
                "drafts": [],
            }),
            0.31,
            8,
            "success",
            &[],
        );
    }

    if prompt.contains("[VOTE]") {
        s.say("I'll verify the provider packages with the rc-verification skill.")?;
        s.tool("Skill", json!({ "skill": "rc-verification" }))?;
        s.tool("Bash", json!({ "command": "shasum -a 512 -c *.sha512" }))?;
        s.result("example_lumen_providers_amazon-9.2.0.tar.gz: OK\n… (41 more)", false)?;
        return s.finish(
            json!({
                "summary": "All 42 provider packages verified: signatures, checksums, licences and a clean build. Drafted +1 (non-binding).",
                "outcome": "ok",
                "findings": [],
                "action_items": [
                    { "title": "Verify signatures for providers 2026-12-10", "priority": "recommended", "owner": "me", "tags": ["lumen", "rc"], "due": day(0),
                      "how": "Spot-check two signatures yourself before sending the vote." },
                    { "title": "Wait for the [RESULT] of the providers vote", "priority": "optional", "owner": "someone", "tags": ["lumen"] },
                ],
                "drafts": [{ "action": "dev-list-reply", "subject": "Re: [VOTE] Release Lumen Providers 2026-12-10",
                    "body": "+1 (non-binding)\n\nChecked on macOS 15 (arm64), Python 3.12:\n- signatures and checksums\n- licences (RAT)\n- reproducible wheel build\n- the provider smoke tests",
                    "rationale": "Every required check passed." }],
            }),
            2.12,
            26,
            "success",
            &[],
        );
    }

    s.say("Done.")?;
    s.finish(empty_result("Nothing to report."), 0.05, 2, "success", &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_is_an_iso_date() {
        let d = day(2);
        assert_eq!(d.len(), 10);
        assert!(chrono::NaiveDate::parse_from_str(&d, "%Y-%m-%d").is_ok());
    }

    #[test]
    fn the_stream_ends_with_a_parseable_result() {
        let mut buf = Vec::new();
        Stream(&mut buf).finish(empty_result("ok"), 0.1, 1, "success", &["Bash"]).expect("written");
        let v: Value = serde_json::from_slice(&buf).expect("json line");
        assert_eq!(v["type"], "result");
        assert_eq!(v["is_error"], false);
        assert_eq!(v["permission_denials"][0]["tool_name"], "Bash");
    }
}
