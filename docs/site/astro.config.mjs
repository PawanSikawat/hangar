import { defineConfig, passthroughImageService } from 'astro/config';
import starlight from '@astrojs/starlight';
import starlightSidebarTopics from 'starlight-sidebar-topics';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import rehypeRepoLinks from './plugins/rehype-repo-links.mjs';
import { generate } from './scripts/generate.mjs';

// The pages and the sidebar are generated from the repository's docs/*.md; `npm run dev` and `npm run build`
// already do this, and doing it here too means a bare `astro build` never sees stale pages.
generate({ quiet: true });
const topics = JSON.parse(readFileSync(new URL('./src/topics.generated.json', import.meta.url), 'utf8'));
const SITE = 'https://hangar-ops.github.io';
const BASE = '/hangar';

export default defineConfig({
  site: SITE,
  base: BASE,
  trailingSlash: 'always',
  image: { service: passthroughImageService() },
  markdown: {
    rehypePlugins: [[rehypeRepoLinks, { root: fileURLToPath(new URL('../..', import.meta.url)), repo: 'https://github.com/hangar-ops/hangar' }]],
  },
  integrations: [
    starlight({
      title: 'Hangar',
      description: 'Hangar is a local-first control plane for agentic automations: it schedules and follows runs of the AI tools you already use, confines each run to what its definition allows, and holds every outward action for your decision.',
      logo: { src: './src/assets/logo-mark.svg', alt: 'Hangar' },
      favicon: '/assets/favicon.svg',
      social: [{ icon: 'github', label: 'GitHub', href: 'https://github.com/hangar-ops/hangar' }],
      editLink: { baseUrl: 'https://github.com/hangar-ops/hangar/edit/main/docs/site/' },
      lastUpdated: true,
      customCss: ['./src/styles/fonts.css', './src/styles/theme.css'],
      tableOfContents: { minHeadingLevel: 2, maxHeadingLevel: 3 },
      expressiveCode: {
        themes: ['github-light', 'github-dark'],
        styleOverrides: { borderRadius: '10px', codeFontFamily: 'var(--sl-font-mono)', uiFontFamily: 'var(--sl-font)' },
      },
      head: [
        { tag: 'meta', attrs: { name: 'theme-color', content: '#7c3aed' } },
        { tag: 'link', attrs: { rel: 'apple-touch-icon', href: `${BASE}/assets/favicon.png` } },
        { tag: 'meta', attrs: { property: 'og:image', content: `${SITE}${BASE}/assets/social-preview.png` } },
        { tag: 'meta', attrs: { name: 'twitter:card', content: 'summary_large_image' } },
      ],
      components: {
        Header: './src/components/Header.astro',
        SiteTitle: './src/components/SiteTitle.astro',
        PageFrame: './src/components/PageFrame.astro',
        Sidebar: './src/components/Sidebar.astro',
        PageTitle: './src/components/PageTitle.astro',
        Footer: './src/components/Footer.astro',
        ThemeProvider: './src/components/ThemeProvider.astro',
        ThemeSelect: './src/components/ThemeSelect.astro',
        MobileMenuFooter: './src/components/MobileMenuFooter.astro',
      },
      plugins: [starlightSidebarTopics(topics)],
    }),
  ],
});
