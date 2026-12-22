# Hangar website

The marketing and docs site for [Hangar](https://github.com/PawanSikawat/hangar), at
https://pawansikawat.github.io/hangar/ (staging preview: `/hangar/dev/`).

Astro 5, fully static, with `@astrojs/sitemap`. Geist and Geist Mono are self-hosted (`public/fonts`, with their licence).

## Develop

```sh
cd site
npm install
npm run dev        # http://localhost:4321/hangar/
npm run build      # -> dist/  (base /hangar/)
npm run preview    # serve the production build
npm test           # unit tests for the changelog parser
npm run check:links   # after a build: every href, src and url() must exist under the base
```

`BASE_PATH=/hangar/dev/ npm run build` builds the staging variant. The changelog is read from the
repository's GitHub releases at build time (`GITHUB_TOKEN` raises the API rate limit); if that fails
the page says so and links to the releases instead of failing the build.

## Pages

- `/` the landing page, composed from `src/components/*`
- `/changelog` built from the releases
- `/docs` links to the Markdown docs in the repository; it does not copy them

## Deploy

`.github/workflows/site.yml` builds `main`'s `site/` into `/hangar/` and, when a `site-dev` branch
exists, that branch's `site/` into `/hangar/dev/`. It always runs from `main`'s copy of the workflow: on
pushes to `main` that touch `site/`, every six hours (which also refreshes the changelog), and by hand.
After pushing `site-dev`, run `gh workflow run site.yml --ref main` or wait up to six hours.
One-time setup: repository **Settings > Pages > Source: GitHub Actions**.
See [AGENTS.md](AGENTS.md) for the working rules.

## Brand

Violet `#7c3aed` (light `#a78bfa`, `#c4b5fd`), ink `#0b0c10`, panels `#14161c`, lines `#262a33`. Dark is the
default theme; the header toggle switches to light and remembers the choice. Screenshots in `public/screens`
and `public/og.png` are copies of `docs/assets`; refresh them when those change.
