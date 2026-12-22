// @ts-check
import { defineConfig } from 'astro/config';
import sitemap from '@astrojs/sitemap';

// GitHub Pages project site. main builds with base "/hangar/" (production);
// the site-dev branch builds with BASE_PATH=/hangar/dev/ (staging preview).
const raw = process.env.BASE_PATH || '/hangar/';
const base = raw.endsWith('/') ? raw : `${raw}/`;

export default defineConfig({
  site: 'https://pawansikawat.github.io',
  base,
  trailingSlash: 'ignore',
  integrations: [sitemap()],
  build: { inlineStylesheets: 'auto' },
});
