# UI work

> Reference file, read on demand. **Read when:** changing anything under `crates/server/ui/`, the mockups on the `designs` branch, or the UI walkthrough.

## Mockups first (hard rule)

1. In the `designs` worktree (`../hangar-designs`, branch `designs`), run `console/sync.sh` so mockups use the current `components.js` and CSS.
2. Draw every state the change touches in `console/views/<page>.js`: default, selected, dialogs, empty, loading, error, narrow width. New styles go in `console/proposed.css` until built.
3. `node console/render.mjs --views <pages>`; review dark, light and 1000 px shots. Fix what is off.
4. Commit the mockups to `designs`, then build on `main` to match. Move proposed styles into `views.css`, run `sync.sh`, empty `proposed.css`.
5. Extend `scripts/ui-walk.mjs` with the new states (named `<view>-<state>`, like the mockups), run it, and compare real and mock screens side by side.

## Conventions

- The sidebar is `NAV` in `shell.js`; the Library's five pages are `LIBRARY` there (#30), shown as a tab strip (`#subnav`) and never as sidebar entries. A page under it sets crumbs with `libCrumbs(tab, …)`. The `.main` grid has a row for the strip: a new top-level element needs its own `grid-row`.
- One page per `views/<page>.js`; shared behaviour in `page.js` (layout, URL state, overlays, keys), components in `components.js`, tag pieces in `tags.js`.
- Filters, tabs and selection live in the URL hash. Opening an item keeps the list's filter.
- Keyboard-first: every list has `j`/`k`; page keys via `pageKeys`. Shortcuts act on the open item (the router clears a stale highlight when the selection changes). `j`/`k` only highlight: a shortcut pressed on a highlighted row other than the open one opens that row and says so, and the same key again acts. Never act on, or read a form for, an item the pane does not show (#40 WEB-F01: the Inbox sent the open draft's text as the highlighted one's).
- A live refresh must not redraw a pane the user is typing in.
- Violet marks only what is selected or primary.
