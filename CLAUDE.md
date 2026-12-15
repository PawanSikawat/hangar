# Working on Hangar

## UI changes: mockups first (hard rule)

Every UI design or change starts with mockups on the `designs` branch, before any code in `crates/server/ui/`. This includes small changes: a field, a filter, a dialog.

1. In the `designs` worktree, run `console/sync.sh` so the mockups use the current components.
2. Draw every state the change touches in `console/views/<page>.js`: default, selected, dialogs, empty, error and narrow width.
3. Run `node console/render.mjs --views <pages>` and review both themes and the 1000 px shots.
4. Commit the mockups to `designs`, then build the change on `main` to match them.
5. Extend `scripts/ui-walk.mjs` with the new states. Run it and compare its screenshots with the mockups of the same name.

## Checks before a change is done

```sh
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo build --release && node scripts/ui-walk.mjs --out /tmp/walk
```

## Conventions

- Definitions are files in the Hangar home and are the source of truth. The UI edits them in place, changing only the part being edited, and the engine reloads them.
- Markup goes through `components.js` (`html\`…\``). Page CSS goes in `views.css`, using tokens only.
- Commits: the owner commits. Never add co-author trailers.
