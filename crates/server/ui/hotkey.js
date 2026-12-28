// How a `capture_hotkey` reads on screen (#91): `ctrl+option+h` as `⌃⌥H`. Pure, so a test can load it alone.

const SYMBOLS = { ctrl: "⌃", option: "⌥", shift: "⇧", cmd: "⌘" };

/** `ctrl+option+h` as the menu shows it: `⌃⌥H`. Anything else is shown as written. */
export function hotkeyText(spec) {
  const parts = String(spec).split("+");
  if (parts.length < 2 || !parts[parts.length - 1] || !parts.slice(0, -1).every((p) => SYMBOLS[p])) return String(spec);
  const key = parts[parts.length - 1];
  return parts.slice(0, -1).map((p) => SYMBOLS[p]).join("") + (key === "space" ? "Space" : key.toUpperCase());
}
