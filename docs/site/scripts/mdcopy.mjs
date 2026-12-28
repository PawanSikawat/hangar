// The Markdown copy of a page ("Copy page as Markdown"): pasted elsewhere, its site-relative links must still lead somewhere.
import { scanLines } from './split.mjs';

export const ORIGIN = 'https://hangar-ops.github.io';

/** body: the page's Markdown; url: its path without the base ('definitions/alerts', '' for the home). */
export function absolutize(body, url) {
  const page = `${ORIGIN}/hangar/${url ? url.replace(/\/?$/, '/') : ''}`;
  return scanLines(body)
    .map(({ text, inFence }) => (inFence ? text : text
      .replace(/\]\(#_top\)/g, `](${page})`)
      .replace(/\]\(\/hangar\//g, `](${ORIGIN}/hangar/`)
      .replace(/(href|src)="\/hangar\//g, `$1="${ORIGIN}/hangar/`)))
    .join('\n');
}
