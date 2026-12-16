# Releasing and CI

> Reference file, read on demand. **Read when:** cutting a release, changing CI or the release workflow, `install.sh`, or `hangar test`. The owner-facing steps are in `docs/releasing.md`.

- `ci.yml` runs on pushes to `main` and on pull requests: fmt, clippy, tests (job `rust`), `cargo audit` against RustSec (job `audit`; a vulnerability fails it, unmaintained notices do not), and a release build plus `scripts/ui-walk.mjs` in headless Chrome and `scripts/scenarios.mjs` (job `ui`, screenshots kept as an artifact).
- `release.yml` runs on a `v*` tag: CI must have passed on the tagged commit (job `tested` waits up to 40 minutes for it), the tag must equal `version` in the root `Cargo.toml`; it builds `aarch64-apple-darwin`, `x86_64-apple-darwin` (cross-built on Apple silicon, not smoke-tested) and `x86_64-unknown-linux-gnu`; smoke-tests native binaries with `hangar --version` and `hangar test --no-serve`; publishes `hangar-<target>.tar.gz`, its `.sha256`, and `install.sh`.
- Asset names carry no version, so `releases/latest/download/hangar-<target>.tar.gz` always works.
- The repository is private: downloads need `gh` signed in with access. `install.sh` uses `gh` when it can and falls back to curl (public repos only, HTTPS and TLS 1.2+ enforced), and warns when `HANGAR_REPO` points elsewhere. Build attestations wait for the first public release (#12).
- `hangar test` is the offline demo used by CI, the walkthrough and new users: it embeds `crates/cli/demo/` and answers runs with the hidden `hangar fake-claude` and `hangar fake-codex` (its discuss automation runs on Codex; the seed records a labelled safety check for the fakes). Keep its story in step with the mockups' sample data.
- Use only first-party actions (`actions/*`) on their Node 24 majors (checked 2026-12-15: checkout v7, cache v6, setup-node v7, upload-artifact v7, download-artifact v8); a release job holds `contents: write`.
