# Hangar design mockups

Static mockups of Hangar's console: every page and every state a click can reach, in both themes, with sample data. They live on this `designs` branch, apart from the app. The shipped UI is `crates/server/ui/` on `main`.

UI work follows "mockups first, then build". Draw the page and its states here, render them, review them in both themes, and only then change the console.

## What is here

| Path | What it is |
|---|---|
| `console/gallery.html` | Every page and state, in both themes. Start here. |
| `console/viewer.html` | One screen at a time; arrow keys step, `D` switches theme, `F` toggles fit. |
| `console/index.html` | The shell one screen renders into: `index.html?view=<page>&state=<state>&theme=dark\|light`. |
| `console/views/` | One file per page (`items.js`, `inbox.js`, …) registering its states. |
| `console/mock.js` | The shell (sidebar, top bar, status line), the page registry and the overlays (dialogs, toasts, palette). |
| `console/proposed.css` | Styles for designs that are not built yet. When a design is built, they move into the app's `views.css` and are deleted here. |
| `console/tags.js` | Static drawings of the app's interactive tag pieces (filter strip, tag editor). |
| `console/data.js` | The sample world every page draws from: four automations and their runs, items and drafts. |
| `console/components.js`, `styles.css`, `views.css`, `md.js` | **Copies** of the app's design system, made by `sync.sh`. Mockups use the real components, so a mockup and the build share markup and CSS. |
| `console/render.mjs` | Renders every page × state × theme to `console/shots/` (split pages also at 1000 px) and writes `shots/manifest.json` for the viewer. |
| `console/spec/functionality-inventory.md` | What each page does, its endpoints and its keys. |

`console/shots/` is generated and not committed. Render it after a checkout.

## Run it locally

```bash
git worktree add ../hangar-designs designs   # once, from a main checkout
cd ../hangar-designs/console
./sync.sh ../../hangar                        # copy the app's components and CSS
node render.mjs                               # Node 22+ and Google Chrome; about 90 s
python3 -m http.server 8765 --bind 127.0.0.1
```

Then open <http://127.0.0.1:8765/gallery.html>, or one screen such as <http://127.0.0.1:8765/index.html?view=items&state=selected&theme=light>.

`node render.mjs --views items,inbox` renders some pages only, and `--themes light` renders one theme. The renderer exits non-zero when a page throws or logs an error.

## Adding a mockup

1. Run `./sync.sh` so the mockups use the current components.
2. Add or edit `console/views/<page>.js`. Give each state a `label`, and list the endpoints and behaviour it shows in `covers`. Add a new file to `VIEW_FILES` in `mock.js`.
3. Use the components (`card`, `row`, `tbl`, `pill`, `alert`, `empty`, …) and the tokens. Do not write a new component's markup by hand. If a page needs one, add it to the app's `components.js` first, then sync.
4. Draw every state a click can reach: tabs, menus, dialogs, validation, empty, loading, error, and narrow widths. Violet marks only what is selected or primary.
5. Render, look at both themes and the 1000 px shots, fix what is off, then build it in the app.

## Checking the app against the mockups

`scripts/ui-walk.mjs` on `main` drives the real app through the same states with clicks and keys, against an offline demo home. It saves its screenshots under the same names as these mockups, so the two can be compared side by side.
