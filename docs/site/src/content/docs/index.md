---
title: Documentation
description: "Hangar is a local-first control plane for agentic automations, running on your Mac or Linux machine. It schedules and follows runs of the AI tools you already use (Claude Code, Codex, Antigravity)."
tableOfContents:
  minHeadingLevel: 2
  maxHeadingLevel: 2
---

<p class="fs-lead">Let AI agents do recurring work unattended, and still trust what they do. Hangar is a local-first control plane for agentic automations, running on your Mac or Linux machine. It schedules and follows runs of the AI tools you already use (Claude Code, Codex, Antigravity).</p>

<div class="fs-btns not-content"><a class="fs-btn fs-btn-primary" href="/hangar/getting-started/">Get started<svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14"/><path d="m12 5 7 7-7 7"/></svg></a><a class="fs-btn fs-btn-ghost" href="/hangar/architecture/"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83Z"/><path d="m22 17.65-9.17 4.16a2 2 0 0 1-1.66 0L2 17.65"/><path d="m22 12.65-9.17 4.16a2 2 0 0 1-1.66 0L2 12.65"/></svg>How it is built</a></div>

It confines each run to exactly what its definition allows, holds every outward action for your decision, and gets better from how you decide. Scheduled agents are now built into the coding tools themselves. Hangar is the layer around them for work that reads untrusted input and touches the outside world: mailing lists, pull requests, inboxes, shared docs.

```sh
hangar test            # an offline demo with sample data, opened in your browser
hangar init            # example definitions in ~/Hangar
hangar serve --open    # the app, at http://127.0.0.1:7878
```

## A new automation in one sentence

Open **Automations**, click **New…** and say what you want done, in your own words. Your AI tool drafts the automation; Hangar, not the AI tool, decides what it may do, and every new automation starts paused, read-only and with nothing sent without your approval.

<div class="fs-shot not-content">
<img class="fs-shot-light" src="/hangar/assets/screens/new-automation-light.png" alt="The New automation dialog with the sentence: Every Monday at 9, summarise my open pull requests and post a team note.">
<img class="fs-shot-dark" src="/hangar/assets/screens/new-automation-dark.png" alt="The New automation dialog with the sentence: Every Monday at 9, summarise my open pull requests and post a team note.">
</div>

## What do you want to do?

<div class="fs-cards not-content">
<a class="fs-card" href="/hangar/getting-started/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M13 2 3 14h9l-1 8 10-12h-9l1-8z"/></svg></span><span><span class="fs-card-title">Install and try it<svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14"/><path d="m12 5 7 7-7 7"/></svg></span><span class="fs-card-text">Install Hangar, try it offline, start your own home.</span></span></a>
<a class="fs-card" href="/hangar/using-the-app/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M22 10 12 5 2 10l10 5 10-5Z"/><path d="M6 12v5c3 3 9 3 12 0v-5"/></svg></span><span><span class="fs-card-title">Use the app<svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14"/><path d="m12 5 7 7-7 7"/></svg></span><span class="fs-card-text">The pages of Hangar's web app and their keys.</span></span></a>
<a class="fs-card" href="/hangar/definitions/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 9h16M4 15h16M10 3 8 21M16 3l-2 18"/></svg></span><span><span class="fs-card-title">Write definitions<svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14"/><path d="m12 5 7 7-7 7"/></svg></span><span class="fs-card-text">Every field of the files in your home folder.</span></span></a>
<a class="fs-card" href="/hangar/architecture/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83Z"/><path d="m22 17.65-9.17 4.16a2 2 0 0 1-1.66 0L2 17.65"/><path d="m22 12.65-9.17 4.16a2 2 0 0 1-1.66 0L2 12.65"/></svg></span><span><span class="fs-card-title">See how it is built<svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14"/><path d="m12 5 7 7-7 7"/></svg></span><span class="fs-card-text">The crates, the run lifecycle and the confinement model.</span></span></a>
</div>

## Where else to look

<div class="fs-cards fs-cards-3 not-content">
<a class="fs-card fs-card-left" href="/hangar/principles/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/></svg></span><span><span class="fs-card-title">Principles</span><span class="fs-card-text">The rules Hangar is built on.</span></span></a>
<a class="fs-card fs-card-left" href="/hangar/extending/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 22v-5M9 8V2M15 8V2M18 8v5a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V8Z"/></svg></span><span><span class="fs-card-title">Extending Hangar</span><span class="fs-card-text">Add to Hangar without code, or in Rust.</span></span></a>
<a class="fs-card fs-card-left" href="/hangar/roadmap/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 15s1-1 4-1 5 2 8 2 4-1 4-1V3s-1 1-4 1-5-2-8-2-4 1-4 1z"/><path d="M4 22v-7"/></svg></span><span><span class="fs-card-title">Roadmap</span><span class="fs-card-text">What is planned, and what is deliberately not.</span></span></a>
</div>
