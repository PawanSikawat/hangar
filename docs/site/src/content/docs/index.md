---
title: Documentation
description: "Hangar is a local-first control plane for agentic automations, running on your Mac or Linux machine. It schedules and follows runs of the AI tools you already use (Claude Code, Codex, Antigravity)."
tableOfContents:
  minHeadingLevel: 2
  maxHeadingLevel: 2
---

<p class="fs-lead">Let AI agents do recurring work unattended, and still trust what they do. Hangar is a local-first control plane for agentic automations, running on your Mac or Linux machine. It schedules and follows runs of the AI tools you already use (Claude Code, Codex, Antigravity).</p>

<div class="fs-btns not-content"><a class="fs-btn fs-btn-primary" href="/hangar/getting-started/">Get started<svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14"/><path d="m12 5 7 7-7 7"/></svg></a><a class="fs-btn fs-btn-ghost" href="/hangar/start/concepts/"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83Z"/><path d="m22 17.65-9.17 4.16a2 2 0 0 1-1.66 0L2 17.65"/><path d="m22 12.65-9.17 4.16a2 2 0 0 1-1.66 0L2 12.65"/></svg>How Hangar works</a></div>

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

## Find your path

Pick what describes you best; every path links on to the next step.

<div class="fs-cards not-content">
<a class="fs-card" href="/hangar/start/concepts/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M2 3h6a4 4 0 0 1 4 4v14a3 3 0 0 0-3-3H2z"/><path d="M22 3h-6a4 4 0 0 0-4 4v14a3 3 0 0 1 3-3h7z"/></svg></span><span><span class="fs-card-title">New to Hangar<svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14"/><path d="m12 5 7 7-7 7"/></svg></span><span class="fs-card-text">What Hangar is, the handful of words it uses, and how one piece of work flows from start to your approval.</span></span></a>
<a class="fs-card" href="/hangar/getting-started/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M13 2 3 14h9l-1 8 10-12h-9l1-8z"/></svg></span><span><span class="fs-card-title">Install and try it<svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14"/><path d="m12 5 7 7-7 7"/></svg></span><span class="fs-card-text">Install on macOS, Linux or Windows (WSL2), try the offline demo, then make your own home.</span></span></a>
<a class="fs-card" href="/hangar/use/daily-use/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M22 12h-6l-2 3h-4l-2-3H2"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/></svg></span><span><span class="fs-card-title">Use the app every day<svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14"/><path d="m12 5 7 7-7 7"/></svg></span><span class="fs-card-text">What needs you, how to read a run, and how to approve, edit or reject a draft.</span></span></a>
<a class="fs-card" href="/hangar/start/first-automation/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 20h9"/><path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z"/></svg></span><span><span class="fs-card-title">Build automations<svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14"/><path d="m12 5 7 7-7 7"/></svg></span><span class="fs-card-text">Your first automation, then step-by-step tutorials and a guide for every part.</span></span></a>
<a class="fs-card" href="/hangar/operate/home-folder/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><rect x="2" y="3" width="20" height="8" rx="2"/><rect x="2" y="13" width="20" height="8" rx="2"/><path d="M6 7h.01M6 17h.01"/></svg></span><span><span class="fs-card-title">Run and look after it<svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14"/><path d="m12 5 7 7-7 7"/></svg></span><span class="fs-card-text">The home folder, keeping it on, backups, upgrades, and fixing what goes wrong.</span></span></a>
<a class="fs-card" href="/hangar/operate/security-model/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/></svg></span><span><span class="fs-card-title">Check it is safe<svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14"/><path d="m12 5 7 7-7 7"/></svg></span><span class="fs-card-text">What Hangar promises, how it holds outward actions and confines each run.</span></span></a>
</div>

## Look something up

<div class="fs-cards fs-cards-3 not-content">
<a class="fs-card fs-card-left" href="/hangar/reference/cli/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="m4 17 6-6-6-6"/><path d="M12 19h8"/></svg></span><span><span class="fs-card-title">Command line</span><span class="fs-card-text">Every command and flag.</span></span></a>
<a class="fs-card fs-card-left" href="/hangar/definitions/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 9h16M4 15h16M10 3 8 21M16 3l-2 18"/></svg></span><span><span class="fs-card-title">Definitions</span><span class="fs-card-text">Every field of every file in a home.</span></span></a>
<a class="fs-card fs-card-left" href="/hangar/reference/glossary/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01"/></svg></span><span><span class="fs-card-title">Glossary</span><span class="fs-card-text">Every Hangar word, in a sentence or two.</span></span></a>
<a class="fs-card fs-card-left" href="/hangar/operate/troubleshooting/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="10"/><path d="M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3"/><path d="M12 17h.01"/></svg></span><span><span class="fs-card-title">Troubleshooting</span><span class="fs-card-text">Symptom, cause and fix.</span></span></a>
<a class="fs-card fs-card-left" href="/hangar/architecture/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83Z"/><path d="m22 17.65-9.17 4.16a2 2 0 0 1-1.66 0L2 17.65"/><path d="m22 12.65-9.17 4.16a2 2 0 0 1-1.66 0L2 12.65"/></svg></span><span><span class="fs-card-title">How it is built</span><span class="fs-card-text">The crates, the run lifecycle and confinement.</span></span></a>
<a class="fs-card fs-card-left" href="/hangar/roadmap/"><span class="fs-card-ic"><svg class="fs-i" viewBox="0 0 24 24" aria-hidden="true"><path d="M4 15s1-1 4-1 5 2 8 2 4-1 4-1V3s-1 1-4 1-5-2-8-2-4 1-4 1z"/><path d="M4 22v-7"/></svg></span><span><span class="fs-card-title">Roadmap</span><span class="fs-card-text">What is planned, and what is deliberately not.</span></span></a>
</div>
