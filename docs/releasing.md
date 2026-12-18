# Releasing

## CI

Every push to `main` and every pull request runs `.github/workflows/ci.yml`:

- **Format, lints, tests**: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test --workspace`. Test binaries are built with line tables only (`CARGO_PROFILE_DEV_DEBUG=line-tables-only`), and every Rust job first removes the runner image's unused SDKs: with full debug info the tests filled the runner's disk.
- **Changed-line coverage**: `cargo llvm-cov`, then `scripts/patch-coverage.mjs`: at least 95% of the Rust lines the change adds or edits, outside tests, must run in the tests.
- **Dependency advisories**: `cargo audit` against the RustSec database. A known vulnerability fails it; "unmaintained" notices are listed only.
- **UI walkthrough**: a release build, then `scripts/ui-walk.mjs` against `hangar test` in headless Chrome. The screenshots are kept as the `ui-walk-screens` artifact for two weeks.
- **End-to-end scenarios**: `scripts/scenarios.mjs` on the same build (the real-mail scenario is skipped; it needs `HANGAR_SCENARIO_MAIL`).

## Cutting a release

1. Set the new version in the root `Cargo.toml` (`[workspace.package] version`), run `cargo build` so `Cargo.lock` follows, and commit.
2. Tag and push the tag (the tag must equal the version, with a `v`):

   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```

3. `.github/workflows/release.yml` waits until CI has passed on the tagged commit (push the commit to `main` first), checks the tag against the version, builds the binaries, runs `hangar --version` and `hangar test --no-serve` on the native ones, and publishes a GitHub release with notes generated from the merged changes:

   | Asset | For |
   |---|---|
   | `hangar-aarch64-apple-darwin.tar.gz` | macOS, Apple silicon |
   | `hangar-x86_64-apple-darwin.tar.gz` | macOS, Intel |
   | `hangar-x86_64-unknown-linux-gnu.tar.gz` | Linux x86_64 (glibc 2.35+) |
   | `*.sha256` | the checksum of each archive |
   | `install.sh` | picks the right archive, checks it, installs it |

   Asset names carry no version, so `releases/latest/download/<asset>` always points at the newest release.

## Installing

See the README's Install section. While the repository is private, downloads need the GitHub CLI signed in with access; `install.sh` uses it automatically and falls back to plain `curl` once the repository (or its releases) are public. Binaries installed this way are not quarantined by macOS, so they run without a Gatekeeper prompt; a binary downloaded with a browser needs `xattr -d com.apple.quarantine hangar` first.

## Checking a release by hand

```sh
hangar --version
hangar test            # the whole flow on a demo home, offline
```
