// The words that depend on the operating system the server reports (T13-F009, #88): `os` in `GET /api/meta`, Rust's
// `std::env::consts::OS`. "macos" is the Mac; every other value is worded as Linux. An unknown `os` (the answer did not
// come) keeps the Mac's words, which the page was drawn with before. Pure apart from `loadOs`, so the tests and the mockups share it.
export const isMac = (os) => os === undefined || os === null || os === "macos";

/** How to install an AI tool that is not installed: the same on every system, except Codex, whose package manager on a Mac
 *  is Homebrew and elsewhere npm. */
export function installHint(os, id) {
  if (id === "codex") return isMac(os) ? "brew install codex" : "npm install -g @openai/codex";
  return { claude: "npm install -g @anthropic-ai/claude-code", antigravity: "curl -fsSL https://antigravity.google/install.sh | sh" }[id] || `install ${id} with your package manager`;
}

/** The key that opens Go to…, as it is written on the key: ⌘K on a Mac, Ctrl K elsewhere. */
export const findKey = (os) => (isMac(os) ? "⌘K" : "Ctrl K");
/** The key that saves a capture. */
export const saveKey = (os) => (isMac(os) ? "⌘↵" : "Ctrl ↵");
/** `text` with every ⌘K in it written the way the system writes it (the server words a measure with ⌘K). */
export const withFindKey = (text, os) => String(text).replaceAll("⌘K", findKey(os));

let known;
/** The server's `os`, asked once and kept. An answer without it (signed out, or the request failed) is not kept, so a later
 *  call asks again. */
export async function loadOs(ask = async () => (await import("./api.js")).api("/meta")) {
  if (known !== undefined) return known;
  try {
    const os = (await ask())?.os;
    if (typeof os === "string") known = os;
    return os;
  } catch {
    return undefined;
  }
}
