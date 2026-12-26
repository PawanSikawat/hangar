// What the first-run page says holds a starter's cost on the tool it will use. Pure, so a test reads it.

/** The monthly cap holds only where the tool reports what a run spent (Claude Code); on Codex and Antigravity the note names
 *  the 15-minute run limit that does hold (#88 R06-F008). */
export function capNote(tool) {
  const tail = "and each drafts only a note to yourself. The try is a shadow run: nothing it drafts is saved or sent.";
  return !tool || tool.id === "claude"
    ? `Read-only, paused, capped at $5 a month, ${tail}`
    : `Read-only, paused, stopped after 15 minutes a run (${tool.name} does not report what a run spends, so no monthly cap applies), ${tail}`;
}
