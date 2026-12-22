// What the desktop notification target is called (#51). The target is one thing, stored as `macos`
// and sent as `macos` in the API; only the words shown depend on the platform the server runs on
// (`os` in `GET /api/meta`, Rust's `std::env::consts::OS`). Pure, so the mockups share it.

/** The words for the desktop target: "This Mac" on macOS, "This computer" everywhere else. */
export function desktopWords(os) {
  const mac = os === "macos";
  return {
    name: mac ? "This Mac" : "This computer",
    lower: mac ? "this Mac" : "this computer",
    card: mac ? "macOS notifications" : "Desktop notifications",
    sent: mac ? "macOS" : "desktop",
  };
}

/** A history "sent to" entry with the stored `macos` key shown in the platform's word (`macos (summary)` keeps its suffix). */
export function sentWord(entry, words) {
  return entry === "macos" || entry.startsWith("macos (") ? words.sent + entry.slice("macos".length) : entry;
}
