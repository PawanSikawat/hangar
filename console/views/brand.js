// Logo concepts for Hangar, shown at the sizes they are used: 64 px, the
// 30 px sidebar mark and the 16 px favicon.
import { view, layout, top, html, raw, head, card } from "../mock.js";

const CONCEPTS = [
  ["Arch (current)", "A hangar's arched roof and door: the place where automations are kept.",
    '<path class="mk" d="M7 23V15a9 9 0 0 1 18 0v8" stroke-width="2.4" stroke-linecap="round"/><path class="mk" d="M12 23v-5h8v5" stroke-width="2.4" stroke-linejoin="round"/><path class="mk" d="M5 23h22" stroke-width="2.4" stroke-linecap="round"/>'],
  ["Open door, spark inside", "The arch with its door open and a spark inside: an AI tool at work, kept indoors.",
    '<path class="mk" d="M6 24V15a10 10 0 0 1 20 0v9" stroke-width="2.4" stroke-linecap="round"/><path class="mkf" d="M16 13.5l1.3 3.2 3.2 1.3-3.2 1.3L16 22.5l-1.3-3.2-3.2-1.3 3.2-1.3z"/>'],
  ["Nested arches", "Three arches inside each other: many automations, one roof. Reads well at 16 px.",
    '<path class="mk" d="M5 24V16a11 11 0 0 1 22 0v8" stroke-width="2.2" stroke-linecap="round"/><path class="mk" d="M10 24v-7a6 6 0 0 1 12 0v7" stroke-width="2.2" stroke-linecap="round"/><path class="mk" d="M15 24v-5.5a1 1 0 0 1 2 0V24" stroke-width="2.2" stroke-linecap="round"/>'],
  ["H under a roof", "The letter H whose crossbar is a runway, under an arched roof: a monogram.",
    '<path class="mk" d="M5 14a11 8 0 0 1 22 0" stroke-width="2.4" stroke-linecap="round"/><path class="mk" d="M10 13v12M22 13v12M10 19h12" stroke-width="2.6" stroke-linecap="round"/>'],
];

const mark = (paths, size) => raw(`<svg viewBox="0 0 32 32" width="${size}" height="${size}" aria-hidden="true"><rect class="tile" width="32" height="32" rx="8"/>${paths}</svg>`);

view("brand", {
  label: "Logo", icon: "sparkle", nav: "", shape: "canvas", summary: "Logo concepts, at the sizes they are used.",
  states: {
    concepts: {
      label: "Four concepts",
      render: () => {
        top(["Design", "Logo"]);
        layout("canvas").detail(html`
          ${head("Logo concepts", ["64 px", "30 px (sidebar)", "16 px (favicon)"], "The current arch, and three alternatives. Each is drawn on the violet tile, in the accent's ink colour, so it works in both themes.")}
          <div class="logos">${CONCEPTS.map(([name, why, paths]) => card({ title: name, body: html`<div class="logo-c"><div class="sizes">${mark(paths, 64)}${mark(paths, 30)}${mark(paths, 16)}</div><span class="muted">${why}</span></div>` }))}</div>`);
      },
    },
  },
});
