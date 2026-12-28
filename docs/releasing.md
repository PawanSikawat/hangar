# Releasing

## CI

Every push to `main` and every pull request runs `.github/workflows/ci.yml`:

- **Format, lints, tests**: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test --workspace`. Test binaries are built with line tables only (`CARGO_PROFILE_DEV_DEBUG=line-tables-only`), and every Rust job first removes the runner image's unused SDKs: with full debug info the tests filled the runner's disk.
- **Changed-line coverage**: `cargo llvm-cov`, then `scripts/patch-coverage.mjs`: at least 95% of the Rust lines the change adds or edits, outside tests, must run in the tests. Module test files (`tests.rs`, `*_tests.rs`) are tests, and a changed `.rs` file missing from the lcov report fails the gate instead of counting as 100%.
- **Dependency advisories**: `cargo audit` against the RustSec database. A known vulnerability fails it; "unmaintained" notices are listed only. `advisories.yml` runs the same audit every Monday, so an advisory published between pushes is reported too.
- **Menu bar app (macOS job)**: `hangar app install --out` builds, signs and checks the app (`codesign --verify --strict`, `plutil -lint`), and `cargo test` runs with `HANGAR_REQUIRE_SWIFTC=1`, so a missing Swift compiler fails the job instead of skipping `menubar_build`. `install.sh` rebuilds an installed app (`hangar app install --if-installed`) and otherwise only prints a hint; it never installs the app.
- **Install script**: `shellcheck`, then `scripts/install-test.sh` under the runner's `/bin/sh` (dash): `install.sh` against stand-in `gh` and `curl`, covering the verified, refused, signed-out, no-`gh`, pinned, changed, bundle-less and symlinked cases.
- **UI walkthrough**: a release build, then `scripts/ui-walk.mjs` against `hangar test` in headless Chrome. The screenshots are kept as the `ui-walk-screens` artifact for two weeks.
- **End-to-end scenarios**: `scripts/scenarios.mjs` on the same build (the real-mail scenario is skipped; it needs `HANGAR_SCENARIO_MAIL`).
- **Docs site**: when `docs/*.md`, `docs/assets/**` or `docs/site/**` change, `docs/site` runs its unit tests, builds the site from `docs/*.md` and checks that every internal link, `#anchor` and repository path resolves. `.github/workflows/docs.yml` does the same on pull requests and, on `main` (or by hand), publishes it to GitHub Pages at https://hangar-ops.github.io/hangar/. The website itself is in its own repository, hangar-ops/hangar-ops.github.io.
- **Release smoke test**: a release build on `ubuntu-22.04` and on `ubuntu-22.04-arm`, the runners the release builds its Linux binaries on, then `hangar --version` and `hangar test --no-serve` (10 minutes at most), exactly as the release does.

**Locally (optional):** `sh scripts/ci-local.sh [BASE]` runs every job above on the committed HEAD (the release smoke test as `hangar test --no-serve` on this machine, not on Ubuntu 22.04) (uncommitted changes are refused), with coverage against `BASE` (default `origin/main`, so every unpushed commit counts). It runs every job even after one fails, prints each job's result by its CI name, and exits non-zero if any failed; logs are in `$TMPDIR/hangar-ci-local/`. Use it when you want every job before pushing, or when GitHub Actions cannot run. On macOS without rustup's `llvm-tools`, set `LLVM_COV` and `LLVM_PROFDATA`.

## Cutting a release

1. Set the new version in the root `Cargo.toml` (`[workspace.package] version`), run `cargo build` so `Cargo.lock` follows, and commit.
2. Tag and push the tag (the tag must equal the version, with a `v`):

   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```

3. `.github/workflows/release.yml` requires the tagged commit to be on `main` (an ancestor of `origin/main`, so a tag on a pull-request branch fails) and waits until the CI run of the push to `main` for that commit has passed (a green pull-request run does not count; push or merge the commit to `main` first), checks the tag against the version, builds the binaries, runs `hangar --version` and `hangar test --no-serve` on the native ones (CI's `release-smoke` job runs the same on the release's two Linux runners for every commit), and publishes a GitHub release with notes generated from the merged changes:

   | Asset | For |
   |---|---|
   | `hangar-aarch64-apple-darwin.tar.gz` | macOS, Apple silicon |
   | `hangar-x86_64-apple-darwin.tar.gz` | macOS, Intel |
   | `hangar-x86_64-unknown-linux-gnu.tar.gz` | Linux x86_64 (glibc 2.35+) |
   | `hangar-aarch64-unknown-linux-gnu.tar.gz` | Linux ARM64 (glibc 2.35+), built and smoke-tested natively on `ubuntu-22.04-arm` (#52) |
   | `*.sha256` | the checksum of each archive |
   | `*.tar.gz.sigstore.json` | each archive's build attestation (provenance) |
   | `install.sh` | picks the right archive, checks it, installs it |
   | `install.sh.sigstore.json` | the script's own attestation |

   `install.sh` pins no checksum of its own: it downloads the archive's `.sha256` and attestation from the same release, so a new target's checksum exists as soon as a release builds it (the only pinned ones are the archives of v0.1.0, v0.1.1 and v0.1.2, which were signed under the repository's earlier names, `pecsorabs/hangar` and `PawanSikawat/hangar`). On a release made before a target existed, `install.sh` says that release has no build for the machine and installs nothing; 32-bit ARM is refused with a pointer to building from source.

   Before announcing a release, check that every target `docs/getting-started.md` promises has an asset on it (`gh release view <tag> --json assets`): the Linux ARM64 build exists only in releases cut after v0.1.1.

   Asset names carry no version, so `releases/latest/download/<asset>` always points at the newest release.

4. A private repository cannot release: GitHub attests builds only for public repositories, and the `version` job stops with that reason rather than publish an unattested release.

## Trying the release workflow without releasing

Actions > Release > Run workflow (`workflow_dispatch`, any branch) builds and smoke-tests every target, ARM64 included, and keeps the archives as the run's artifacts for download. It needs no tag and skips the `tested` wait. It cannot publish: the jobs that attest or create a release (`attest`, `attest-installer`, `publish`) run only for a tag push (`github.event_name == 'push'`), and the build job holds `contents: read` only. The workflow file must be on the default branch for the button to appear; before that, `gh workflow run release.yml --ref <branch>` works once it is.

## Provenance (#12)

Each archive is attested (`actions/attest-build-provenance`) after CI passed on `main` for the tagged commit, in a job of its own that only downloads the bytes the build job uploaded: the build job compiles every dependency's build scripts and holds no token that could sign anything. `install.sh` is attested in another such job, and the publish job holds `contents: write` only. Every action in the workflows is pinned to a full commit SHA with its version in a comment (`scripts/workflow-check.sh` checks it, and that no job that builds holds `id-token`, `attestations` or `write-all`, in block or flow style, and that a signing job runs nothing but the bundle copy and uses only the signing actions); Dependabot proposes updates to the actions, the Rust crates and the website's npm packages, and its security updates are on. The repository's settings require SHA pinning and allow only actions GitHub owns, and a ruleset on `main` refuses deleting it and force-pushing to it. The attestation says which repository, workflow, tag and kind of runner made those exact bytes; it is signed through GitHub's OIDC identity for that workflow run, so a file swapped on the release page later has none that fits.

`install.sh` resolves the release's tag first, downloads that tag's archive, checksum and bundle, and runs

```sh
gh attestation verify hangar-<target>.tar.gz --repo hangar-ops/hangar \
  --bundle hangar-<target>.tar.gz.sigstore.json \
  --signer-workflow hangar-ops/hangar/.github/workflows/release.yml \
  --source-ref refs/tags/<tag> --deny-self-hosted-runners
```

offline against the bundle, so `gh` needs to be installed but not signed in (checked 2026-12-19 with gh 2.106.0 against another project's attested release: verified signed out; refused with one byte changed, another workflow, another repository or another ref). Pinning the tag means an older release's genuine files cannot be passed off as a newer one. Anything that does not verify is refused and nothing is installed, whatever is set; a `gh` too old to check (no `--source-ref`) is refused with "upgrade it". Without `gh` it refuses too, unless `HANGAR_ALLOW_UNVERIFIED=1`, which installs after the checksum only (no bundle needed) and says so: whoever could replace an archive could replace its checksum.

`install.sh` itself is trusted on first use: check it before running it.

```sh
gh release download v0.2.0 -R hangar-ops/hangar -p install.sh -p install.sh.sigstore.json
gh attestation verify install.sh --repo hangar-ops/hangar --bundle install.sh.sigstore.json \
  --signer-workflow hangar-ops/hangar/.github/workflows/release.yml --source-ref refs/tags/v0.2.0
```

What it does not cover: anyone who can push a `v*` tag can release with an edited `release.yml`, and the attestation would still name that workflow. Restrict who can create `v*` tags with a tag ruleset (below).

### First public release: checklist

This is the end-to-end check #12 leaves open until the repository is public.

1. Make the repository public. Add a tag ruleset for `v*`: only you may create, update or delete those tags.
2. Cut the release as above; check that every archive has a `.sigstore.json`, and so does `install.sh`.
3. On a Mac with `gh` installed and signed out (`gh auth logout`, or `GH_CONFIG_DIR` pointing at an empty folder), run the release's `install.sh`: it must print `Provenance verified`.
4. Change one byte of a downloaded archive and run the `gh attestation verify` line above on it: it must be refused. Run it again with `--source-ref` set to another tag: refused.
5. Tick the acceptance boxes on #12 and close it.

## Installing

See [Getting started](getting-started.md#install). `install.sh` downloads through the GitHub CLI when it is signed in, otherwise with plain `curl`, and either way checks provenance as above. Binaries installed this way are not quarantined by macOS, so they run without a Gatekeeper prompt; a binary downloaded with a browser needs `xattr -d com.apple.quarantine hangar` first.

## Checking a release by hand

```sh
hangar --version
hangar test            # the whole flow on a demo home, offline
```
