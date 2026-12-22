# AGENTS.md: the website (`site/`)

Rules for any AI tool or person changing the website. The repository-wide rules are in the root `AGENTS.md`.

## Branches and deploys

- `main` is production: https://pawansikawat.github.io/hangar/ (base `/hangar/`).
- `site-dev` is the staging preview: https://pawansikawat.github.io/hangar/dev/ (base `/hangar/dev/`).
  It may not exist; then only production ships.
- Site changes land on `site-dev` first, are reviewed on the preview, and are promoted by a pull request from
  `site-dev` to `main`. Do not open feature branch to `main` pull requests for the site: that makes the two
  branches diverge. If they diverge, fast-forward `site-dev` to `main` once, then resume.
- `.github/workflows/site.yml` builds both and publishes them together. It also runs on every published
  release and every six hours, so `/changelog` follows the GitHub releases.

## Base-aware paths (always)

The same build is served under two prefixes. Never write a root path such as `/favicon.svg` or `/changelog`.
Use `import.meta.env.BASE_URL` (`const base = import.meta.env.BASE_URL`, then `${base}changelog`) for every
link, image, font, manifest and endpoint. `robots.txt`, `site.webmanifest` and `llms.txt` are endpoints in
`src/pages/` for this reason. Fonts are declared in `Base.astro`, not in CSS, so their URLs follow the base.

Check before pushing, under both bases:

```sh
npm run build && npm run check:links
BASE_PATH=/hangar/dev/ npm run build && BASE_PATH=/hangar/dev/ npm run check:links
npm test
```

## Content rules

- Say only what the code does. The sources are `README.md` and `docs/`; quote their wording, do not extend it.
- Generic examples only: no real people, and none of the owner's own work or projects.
- Do not copy the docs: `/docs` links to them on GitHub.
- A screenshot comes from `docs/assets/screens` (light and dark). Wording shown in a "quote" is from the docs or
  marked as in the style of the app.

## Workflow rules

The workflow follows the repository's rules (`.agents/rules/releasing.md`): every `uses:` pinned to a full commit
SHA with the version as a trailing comment, first-party `actions/*` only, `contents: read` by default with
`pages: write` and `id-token: write` only on the deploy job, which builds nothing. Run `sh scripts/workflow-check.sh`
after editing it.
