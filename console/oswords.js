// T13-F009 (mockup only): the words that depend on the OS the server reports (`os` in GET /api/meta).
// "linux" stands for every non-macOS server. Pure, so every page shares it.
export const isMac = (os) => os !== "linux";

/** The store a platform has. */
export const keychainName = (os) => (isMac(os) ? "macOS keychain" : "GNOME Keyring or KWallet");
/** The keychain row of Verify safety and the Health warning: the platform's store is named in brackets. */
export const keychain = (os) => `The system keychain (${isMac(os) ? "macOS keychain" : "GNOME Keyring or KWallet"})`;
/** The same store, lower-case, in a sentence. */
export const keychainLower = (os) => `the system keychain (${isMac(os) ? "macOS keychain" : "GNOME Keyring or KWallet"})`;
/** How to install a tool Hangar found missing: a command on macOS, the package manager on Linux. */
export const installHint = (os, id) => (isMac(os) ? ({ codex: "brew install codex" }[id] || `brew install ${id}`) : ({ codex: "npm install -g @openai/codex" }[id] || `install ${id} with your package manager`));
/** The remedy for a program a check could not find. */
export const programRemedy = (os, name) => (isMac(os) ? `brew install ${name}` : `install ${name} with your package manager`);
/** The key that opens Go to… and saves a capture. */
export const modKey = (os) => (isMac(os) ? "⌘" : "Ctrl ");
export const findKey = (os) => (isMac(os) ? "⌘K" : "Ctrl K");
export const saveKey = (os) => (isMac(os) ? "⌘↵" : "Ctrl ↵");
