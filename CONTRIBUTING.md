# Contributing

Building, testing and changing Hangar. Working rules for contributors and AI agents are in [AGENTS.md](AGENTS.md); how the code is laid out is [docs/architecture.md](docs/architecture.md), and where new pieces plug in is [docs/extending.md](docs/extending.md).

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
pre-commit install                      # secret, private-key and personal-info checks
node scripts/ui-smoke.mjs --base http://127.0.0.1:7878 overview items runs   # JS errors + screenshots
cargo build --release && node scripts/ui-walk.mjs --out /tmp/walk            # every screen, driven like a person
node scripts/scenarios.mjs                                                    # end-to-end scenarios against throwaway homes
sh scripts/ci-local.sh                                                        # every CI job on the committed HEAD
node scripts/readme-shots.mjs                                                 # the README's screenshots, after a UI change they show
```

- `scripts/ui-walk.mjs` starts `hangar test` and walks through every screen with clicks and keys. It checks that shortcuts act on the right item and that edits land in the definition files, fails on any JavaScript error, and saves each screen in both themes (and 1000 px wide), named like the mockups on the `designs` branch.
- `scripts/scenarios.mjs` drives the release binary end to end against throwaway homes: the command line, definition checks, the server guard, the approver, runs, events and cases, draft policies, Inbox delivery, a run on each AI tool and a crash during the undo window. With `HANGAR_SCENARIO_MAIL` set to your own address it also sends one real email through Claude Code and Gmail.
- CI runs all of the above on every push that changes code (a change to the docs alone skips them, `scripts/ci-changes.sh`, and builds the docs site instead); tagging `vX.Y.Z` publishes a release ([docs/releasing.md](docs/releasing.md)).
- The docs site is `docs/site/`, generated from `docs/*.md`: `cd docs/site && npm ci && npm test && npm run build && npm run check` ([docs/site/README.md](docs/site/README.md)). The website is in its own repository, [hangar-ops/hangar-ops.github.io](https://github.com/hangar-ops/hangar-ops.github.io).
- In debug builds the UI is served from `crates/server/ui/` on every request: edit, refresh, no rebuild. UI changes start with mockups on the `designs` branch ([docs/design.md](docs/design.md)).

Questions and ideas go to [Discussions](https://github.com/PawanSikawat/hangar/discussions) (Q&A, Ideas, Show and tell); issues are for bugs and work that has been agreed.

New here? Issues labelled [`good first issue`](https://github.com/PawanSikawat/hangar/labels/good%20first%20issue) are small, self-contained and meant as a way in; say on the issue that you are taking one.

Hangar is licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Hangar by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

Security holes: report them privately, as [SECURITY.md](SECURITY.md) says, not in an issue.
