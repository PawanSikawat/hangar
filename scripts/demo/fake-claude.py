#!/usr/bin/env python3
"""A stand-in for `claude -p` that speaks its stream-json protocol, offline.

Hangar runs it like Claude Code: arguments as flags, the prompt on stdin, one
JSON event per line on stdout, ending with a `result` event that carries
`structured_output`. The answer depends on words in the prompt, so a demo home
gets the same runs every time and nothing costs money. Used by the UI
walkthrough (scripts/ui-walk.mjs); never by real automations.

Scenarios (first match wins):
  triage (--tools "")      a triage suggestion
  3.2.0rc2                 keeps running until cancelled
  uv workspaces            fails: budget reached
  SubDAG                   findings, two items, two drafts, a denied tool
  [RESULT]                 the vote passed
  Re: [VOTE]               a follow-up with an item for Claude
  [VOTE]                   +1 drafted
  anything else            a short success
"""
import datetime
import json
import sys
import time


def day(offset):
    """A due date `offset` days from today, as the result contract wants it."""
    return (datetime.date.today() + datetime.timedelta(days=offset)).isoformat()


def emit(event):
    print(json.dumps(event), flush=True)


def say(text):
    emit({"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}})


def tool(name, **inp):
    emit({"type": "assistant", "message": {"content": [{"type": "tool_use", "name": name, "input": inp}]}})


def result(text, error=False):
    emit({"type": "user", "message": {"content": [{"type": "tool_result", "is_error": error, "content": text}]}})


def finish(output=None, cost=0.42, turns=12, subtype="success", denials=()):
    emit({
        "type": "result", "subtype": subtype, "is_error": subtype != "success", "num_turns": turns,
        "result": "done", "total_cost_usd": cost, "structured_output": output,
        "permission_denials": [{"tool_name": d} for d in denials],
    })


def triage(prompt):
    release = "release manager" in prompt.lower()
    finish({
        "priority": "recommended" if release else "optional",
        "owner": "me",
        "tags": ["lumen"] if release else [],
        "how": "Reply on the vote thread, or ping them on Slack with the PR link." if release else None,
        "prompt": None,
        "rationale": "It is a message only you can send, and it unblocks the release." if release else "A personal reminder; nothing depends on it.",
        "confidence": 0.85,
    }, cost=0.004, turns=1)


def main():
    args = sys.argv[1:]
    prompt = sys.stdin.read()
    if "--tools" in args and args[args.index("--tools") + 1] == "":
        return triage(prompt)
    emit({"type": "system", "subtype": "init", "model": "claude-opus-5-5", "tools": ["Read", "Grep", "Glob", "Bash", "Skill", "WebFetch"] * 4})

    if "3.2.0rc2" in prompt:
        say("I'll verify 3.2.0rc2 with the rc-verification skill, starting with signatures and checksums.")
        tool("Skill", skill="rc-verification")
        tool("Bash", command="svn co https://dist.example.org/repos/dist/dev/lumen/3.2.0rc2 rc")
        result("A    rc/example_lumen-3.2.0rc2.tar.gz\nA    rc/example_lumen-3.2.0rc2.tar.gz.asc\nChecked out revision 78211.")
        tool("Bash", command="gpg --verify rc/example_lumen-3.2.0rc2.tar.gz.asc")
        result('gpg: Good signature from "Release Manager <rm@example.org>" [full]')
        say("Signatures and checksums are good for all 14 artefacts. Next: licences with RAT.")
        tool("Bash", command="java -jar rat-0.16.1.jar -d rc/src")
        time.sleep(3600)
        return finish({"summary": "Interrupted.", "outcome": "ok", "findings": [], "action_items": [], "drafts": []})

    if "uv workspaces" in prompt:
        say("I'll read the proposal and try the migration on a scratch branch.")
        tool("Skill", skill="summarize-thread")
        tool("Bash", command="git -C ~/lumen log --oneline -5 -- pyproject.toml")
        result("4f1c2a9 Move providers to uv workspace members\n…")
        return finish(None, cost=6.0, turns=48, subtype="error_max_budget_usd")

    if "SubDAG" in prompt:
        say("I'll read the thread and the PR, then compare the proposal with the TaskGroup docs.")
        tool("Skill", skill="summarize-thread")
        tool("WebFetch", url="https://lists.example.org/thread/k2m-subdag")
        tool("Grep", pattern="SubDagOperator")
        result("lumen-core/src/lumen/operators/subdag.py\ntests/system/example_subdag_operator.py")
        tool("Bash", command="gh pr checkout 4711")
        result("Permission denied: Bash(gh pr checkout 4711) is not allowed for this automation.", error=True)
        return finish({
            "summary": "The proposal deprecates SubDAGs in 3.3 and removes them in 4.0. Consensus so far is positive (4 × +1, no objections). Two gaps: the warning does not name the TaskGroup equivalent per argument, and the new check misses positional calls.\n\nDrafted a reply for the list and a review comment on #4711.",
            "outcome": "findings",
            "findings": [
                {"title": "Positional SubDagOperator calls pass the check", "severity": "issue", "detail": "deprecated_args only inspects keyword arguments"},
                {"title": "Three system tests still use SubDAGs", "severity": "info", "detail": "listed in the reply"},
            ],
            "action_items": [
                {"title": "Reply on the SubDAG deprecation thread", "priority": "recommended", "owner": "me", "tags": ["lumen", "discuss"], "due": day(2),
                 "detail": "The proposal touches the TaskGroup docs you maintain.", "how": "Approve or edit the drafted reply in the inbox, then send it from your mail client."},
                {"title": "Check the three system tests that still use SubDAGs", "priority": "optional", "owner": "claude", "tags": ["lumen"],
                 "prompt": "In ~/lumen, find the system tests that still use SubDagOperator and propose TaskGroup rewrites as a draft PR description."},
            ],
            "drafts": [
                {"action": "dev-list-reply", "subject": "Re: [DISCUSS] Deprecate the SubDAG compatibility layer",
                 "body": "Thanks for writing this up.\n\nI'm +1 on deprecating the SubDAG compatibility layer in 3.3 and removing it in 4.0, with two asks:\n\n1. The deprecation warning should name the TaskGroup equivalent for each SubDagOperator argument, so the migration is mechanical.\n2. Ruff's AIR rules should flag it, like the other 3.x removals.\n\nThree system tests still use SubDAGs (listed in the PR). Happy to take those.",
                 "rationale": "You asked to weigh in on deprecations in your areas. The proposal affects the TaskGroup docs you maintain."},
                {"action": "github-comment", "target": "example/lumen#4711", "subject": "Comment on example/lumen#4711",
                 "body": "The new `deprecated_args` check misses positional arguments: `SubDagOperator(\"name\", dag)` passes it. A test with a positional call would catch it.",
                 "rationale": "The PR adds the deprecation check; a positional call slips through. A short review comment is enough."},
            ],
        }, cost=1.84, turns=31, denials=["Bash"])

    if "[RESULT]" in prompt:
        say("The vote passed; nothing left to do on this thread.")
        return finish({"summary": "Vote passed (5 binding +1). Case closed.", "outcome": "ok", "findings": [], "action_items": [], "drafts": []}, cost=0.08, turns=3)

    if "Re: [VOTE]" in prompt:
        say("The release manager asked about the NOTICE file. I'll check it and draft an answer.")
        tool("Grep", pattern="NOTICE")
        return finish({
            "summary": "The release manager asked whether the NOTICE change is complete. One entry is missing; drafted an answer and an item to open the PR.",
            "outcome": "findings",
            "findings": [{"title": "NOTICE misses the bundled licence of jsonpath-ng", "severity": "issue", "detail": "not a release blocker"}],
            "action_items": [
                {"title": "Open a follow-up PR adding the missing NOTICE entry", "priority": "recommended", "owner": "claude", "tags": ["lumen"],
                 "prompt": "In ~/lumen, add the missing NOTICE entry for jsonpath-ng and open a PR against main titled 'Add jsonpath-ng to NOTICE'."},
            ],
            "drafts": [],
        }, cost=0.31, turns=8)

    if "[VOTE]" in prompt:
        say("I'll verify the provider packages with the rc-verification skill.")
        tool("Skill", skill="rc-verification")
        tool("Bash", command="shasum -a 512 -c *.sha512")
        result("example_lumen_providers_amazon-9.2.0.tar.gz: OK\n… (41 more)")
        return finish({
            "summary": "All 42 provider packages verified: signatures, checksums, licences and a clean build. Drafted +1 (non-binding).",
            "outcome": "ok",
            "findings": [],
            "action_items": [
                {"title": "Verify signatures for providers 2026-12-10", "priority": "recommended", "owner": "me", "tags": ["lumen", "rc"], "due": day(0),
                 "how": "Spot-check two signatures yourself before sending the vote."},
                {"title": "Wait for the [RESULT] of the providers vote", "priority": "optional", "owner": "someone", "tags": ["lumen"]},
            ],
            "drafts": [
                {"action": "dev-list-reply", "subject": "Re: [VOTE] Release Lumen Providers 2026-12-10",
                 "body": "+1 (non-binding)\n\nChecked on macOS 15 (arm64), Python 3.12:\n- signatures and checksums\n- licences (RAT)\n- reproducible wheel build\n- the provider smoke tests",
                 "rationale": "Every required check passed."},
            ],
        }, cost=2.12, turns=26)

    say("Done.")
    return finish({"summary": "Nothing to report.", "outcome": "ok", "findings": [], "action_items": [], "drafts": []}, cost=0.05, turns=2)


if __name__ == "__main__":
    main()
