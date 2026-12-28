# Hangar docs site (Astro Starlight)

The Hangar docs, built with [Astro Starlight](https://starlight.astro.build/) and published at <https://hangar-ops.github.io/hangar/>. The design, components and rules are those of Faucet Stream's docs site, recoloured to Hangar's brand (violet on ink, Geist; dark is the default theme). The website is a separate repository, [hangar-ops.github.io](https://github.com/hangar-ops/hangar-ops.github.io).

## Edit a page

- **`docs/*.md` is the single source of truth** (`hangar docs` embeds `docs/definitions.md` in the binary). Edit the Markdown there, in the same commit as the code it describes. Do not edit anything under `src/content/docs/` except `index.md` and `404.md`: `scripts/generate.mjs` rewrites the rest on every build, and git ignores it.
- The generator splits `definitions.md`, `architecture.md`, `using-the-app.md` and `roadmap.md` into one page per `## ` section (the text before the first `## ` is the file's overview page, which ends with an "In this document" list); every other file is one page. The page title is the heading; a `###` becomes the page's `##`. The URL is `/hangar/<file>/<section-slug>/`, the slug being the heading in lower case with words joined by `-` and a trailing `(#12)` dropped (a repeated title gets `-2`).
- Cross-references keep working: links such as `definitions.md#some-heading`, `architecture.md`, `../README.md` and in-page `#anchors` are rewritten to the page that now holds the target (or to GitHub for a repository file). A link whose target does not exist (or a malformed `%` in an anchor) makes `npm run generate`, and so the build, fail with the file named; `npm test` checks the real docs the same way. Images and links into `docs/assets/` point at the copy on the site; relative `src`/`href` in raw HTML are rewritten too. `npm run check` fails on any link left relative in the built pages. Write links the way GitHub renders them: relative, with GitHub's heading anchors.
- Headings must be ATX (`## Title`) at the start of the line, not setext (underlined), indented or inside a block quote: GitHub numbers repeated ids differently for those, so the generator and `npm test` refuse them.
- A placeholder such as `<id>` written in prose is escaped so it stays visible. Inline code that names an existing repository path (`crates/core/src/lib.rs`) is linked to it on GitHub at build time.
- Each generated page's "Edit page" link points at its source file on GitHub; its "Last updated" date is the date of the last commit that touched that file.
- A new file in `docs/` needs an entry in `src/layout.json`: under `docs` (file, URL slug, split or not) and in a topic group, which is the sidebar. `npm test` fails when a `docs/*.md` is missing from it, and `npm run check` when a page is in no sidebar.
- Hand-written pages are only the docs home (`src/content/docs/index.md`) and the 404 page. Their wording quotes the README and the docs; say only what the code does.
- Notes use asides: `:::note`, `:::tip`, `:::caution`, `:::danger` (optionally `:::note[Title]`), closed by `:::`.

## Run it

```bash
cd docs/site
npm ci
npm run dev       # http://localhost:4321/hangar/ (regenerates the pages once at start; restart after editing docs/)
npm test          # unit tests for the splitter and the link rewriter
npm run build     # generate + static site into dist/ + Markdown copies and sitemap.xml
npm run check     # every internal link, #anchor, image and repository path resolves; every page is in a sidebar
npm run audit     # the spacing audit (needs Chrome; not in CI), see below
```

## Layout

| Path | What it is |
|---|---|
| `src/layout.json` | Which `docs/*.md` become pages (and whether they are split), and the header topics (Learn, Reference, Architecture, Extend, Project) with their sidebar groups. |
| `scripts/split.mjs` | The pure functions: fence-aware splitting, slugs, the anchor map, link rewriting. Tested by `scripts/split.test.mjs`. |
| `scripts/generate.mjs` | Reads `docs/`, writes `src/content/docs/**`, `src/topics.generated.json` and copies `docs/assets` into `public/assets/`. Also run by `astro.config.mjs`. |
| `scripts/postbuild.mjs` | A Markdown copy of every page (for "Copy page as Markdown") and `sitemap.xml`. |
| `scripts/check-links.mjs`, `scripts/audit.mjs`, `scripts/mdcopy.mjs` | `npm run check`, `npm run audit` and the Markdown copies' absolute links. |
| `src/content/docs/` | `index.md` (docs home) and `404.md`, committed; everything else generated. |
| `src/components/` | Starlight overrides: header with topics, search, Ask AI, GitHub and the theme menu; sidebar (topic grid on phones); breadcrumbs; footers; page scripts (table scroll boxes, wide inline code, the "On this page" tracking); a theme provider that makes dark the default. |
| `src/styles/theme.css` | Hangar's tokens mapped onto Starlight's variables, plus every component style, dark and light. |
| `plugins/rehype-repo-links.mjs` | Links inline code that names a repository path to it on GitHub. |
| `public/assets/` | Fonts (Geist, Geist Mono, with the OFL), favicons; `screens/` and `social-preview.png` are copied from `docs/assets/` (ignored by git). |

## Dependencies

- Mermaid is not included: no Hangar doc has a `mermaid` block. If one gets one, vendor the MIT-licensed `mermaid.min.js` under `public/assets/` as Faucet's site does, rather than adding the `mermaid` package (its `elkjs` dependency is GPL/EPL).
- `sharp` (an optional Astro dependency with LGPL libvips binaries) is replaced by the empty stub in `stubs/sharp`. The site uses Astro's passthrough image service, so sharp is never loaded.
- `github-slugger` (ISC) computes heading ids with the same rule as Astro and GitHub, so anchors map exactly.

## Spacing system

Vertical rhythm in page content comes from one place: the "SPACING SYSTEM" block in `src/styles/theme.css`.

- **Scale:** `--fs-s1`…`--fs-s8` = 4, 8, 12, 16, 24, 32, 48, 64 px. Use these, never ad-hoc values.
- **Components have no outer margins.** A new block component is added to the component lists in that block; it never sets its own `margin`.
- **Flow rules:** 16 px between paragraphs and lists; 24 px before and after any component (code, table, aside, cards, buttons, screenshot); 48 px above an `h2`, 32 px above an `h3`; 12 px from a heading to its first block; 32 px after the page lead.
- **Inside components:** spacing is `gap` on the scale, not child margins.
- **Check:** `npm run build && npm run audit` opens every page at 1440 and 390 px in headless Chrome (through `scripts/lib/browser.mjs`) and flags any word broken mid-word in a table cell, any gap under 12 px between neighbouring blocks, any sideways overflow on phones, any table cell whose content crosses its edge and any element outside a scroll box that crosses the text column. Run it after a layout change.

## Table and link rules

- **Tables:** each table sits in a scroll box; columns are divided by a rule; only whole short columns stay on one line, everything else wraps inside its own cell (no cell has a max width, so content never spills into the next column).
- **Repo paths:** inline code that names a path existing in this repository is linked to it on GitHub at build time by `plugins/rehype-repo-links.mjs`; `npm run check` fails if such a link points at a missing path.
- **Containment:** nothing in the text column may cross its edges. Unbreakable words, URLs and paths break as a last resort; inline code over 40 characters wraps everywhere, 21–40 wraps on phones; wrapped code keeps its padding only at its ends.
- **Footnotes** under a table are a `<div class="fs-notes">` list, one note per item, in numeric order (lettered notes after).
