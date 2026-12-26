#!/bin/sh
# A command executor gets the prompt on stdin and HANGAR_RUN_DIR in its
# environment, and reports by writing result.json there. Its inputs are in the file HANGAR_INPUTS_FILE (never in
# the environment, where other programs could read them).
# The value is cut out still JSON-escaped (quotes and backslashes stay escaped), so it pastes into JSON as is.
topic=$(sed -nE 's/.*"topic":"(([^"\\]|\\.)*)".*/\1/p' "$HANGAR_INPUTS_FILE")
cat > "$HANGAR_RUN_DIR/result.json" <<JSON
{
  "summary": "Looked at ${topic:-nothing}. Everything is in order.",
  "outcome": "ok",
  "findings": [],
  "action_items": [
    { "title": "Read the Hangar README", "priority": "recommended", "owner": "me", "tags": ["example"], "how": "Open README.md in the hangar repository." },
    { "title": "Write a first real automation", "priority": "optional", "owner": "agent", "prompt": "Help me write a Hangar automation.yaml for ..." }
  ],
  "drafts": [
    { "action": "reply-by-hand", "subject": "Hello from Hangar", "body": "This is what an approval looks like.", "rationale": "Shows the inbox." }
  ]
}
JSON
echo "wrote result.json"
