# Principles

The rules Hangar is built on. What it does with them: the [README](../README.md).

- **Local first.** Your definitions are plain files in a folder you own (`~/Hangar` by default); runtime records live in one SQLite file next to them. Nothing is uploaded anywhere. This repository holds only the app.
- **Permissions are hard, guidelines are soft.** Guidelines go into the agent's prompt. Anything that must never happen is a permission the AI tool enforces (Claude Code, Codex or Antigravity, each in its own sandbox): an automation can only use the tools, paths, hosts and connector levels it declares, and a tool that cannot enforce them does not get the run.
- **Nothing outward without a decision.** Agents never send or post. They propose drafts, and each automation's permissions decide whether a draft runs on its own (`auto`), waits for you (`approve`) or is refused (`never`). Every decision is in the audit log, with the exact text.
- **Few clicks.** Keyboard-first lists, editing in place, one-key status changes, quick capture from anywhere (`c`), and your AI tool triaging new action items for you.

The order in which Hangar weighs them when they conflict is in [AGENTS.md](../AGENTS.md) ("Primary goal"); the security model is in [Architecture](architecture.md).
