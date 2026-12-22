import type { APIRoute } from 'astro';

const GH = 'https://github.com/PawanSikawat/hangar';

export const GET: APIRoute = ({ site }) => {
  const base = import.meta.env.BASE_URL;
  const u = (p: string) => new URL(`${base}${p}`, site).href;
  const body = `# Hangar

> A local-first control plane for agentic automations. It runs the AI tools you already use (Claude Code, Codex, Antigravity) on recurring work, confines each run to what its definition declares (what each tool can enforce differs: programs and connector levels can be limited only on Claude Code), keeps outward actions waiting for your approval unless you have set an action to auto (every auto action runs inside its contract, with an undo window), and learns from how you decide.

Hangar runs on your Mac; release builds also exist for Linux x86_64 (glibc 2.35+). Definitions are plain files in a folder you own; runs, costs and decisions stay on your machine in a hash-chained audit log. Licensed MIT OR Apache-2.0.

Not built yet: export and import of automations, storage providers (Notion, Confluence), and a native macOS wrapper.

## Site

- [Home](${u('')}): what Hangar is, how it keeps you in control, install
- [Changelog](${u('changelog')}): every release, built from GitHub releases
- [Docs](${u('docs')}): where the documentation lives

## Documentation (in the repository)

- [Getting started](${GH}/blob/main/docs/getting-started.md): install, the offline demo, commands
- [Using the app](${GH}/blob/main/docs/using-the-app.md): the pages of the web app and their keys
- [Writing definitions](${GH}/blob/main/docs/definitions.md): every field of every file
- [Principles](${GH}/blob/main/docs/principles.md): the rules Hangar is built on
- [Architecture](${GH}/blob/main/docs/architecture.md): crates, run lifecycle, confinement, storage
- [Roadmap](${GH}/blob/main/docs/roadmap.md): what comes next

## Project

- [Source](${GH})
- [Releases](${GH}/releases)
- [Security policy](${GH}/blob/main/SECURITY.md)
`;
  return new Response(body, { headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
};
