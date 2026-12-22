## What and why

<!-- One or two lines: what this changes and why. Link the issue it closes, e.g. "Closes #123". -->

## How it was checked

- [ ] `cargo fmt --all` and `cargo clippy --workspace --all-targets -- -D warnings` are clean
- [ ] `cargo test --workspace` passes, with a test for the change
- [ ] `node --test scripts/*.test.mjs` passes (if anything under `crates/server/ui/` or `scripts/` changed)
- [ ] For a UI change: mockups on the `designs` branch, and `scripts/ui-walk.mjs` passes
- [ ] Docs updated where behaviour changed

## Safety

<!-- Does this change what Hangar may send, grant, run or read? If so, say how the owner stays in control (see AGENTS.md "Primary goal"). Otherwise write "No change". -->

<!-- No tokens, private text, or names of real people or projects in code, tests or this description. Contributions are dual licensed under MIT or Apache-2.0. -->
