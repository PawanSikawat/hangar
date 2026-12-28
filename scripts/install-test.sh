#!/bin/sh
# Tests for install.sh (#12): it runs against stand-in `gh`, `curl` and
# `uname` on a PATH made only of the tools it needs, so a real `gh` on the
# machine never takes part and nothing touches the network. The real
# `gh attestation verify` is checked at the first public release
# (docs/releasing.md); these check what install.sh asks of it and does
# with the answer.
#
#   sh scripts/install-test.sh
set -eu

here="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failures=0
T=hangar-aarch64-apple-darwin.tar.gz

# ---- a release: a tarball, its checksum, its provenance bundle ----
rel="$work/release"
mkdir -p "$rel/hangar-aarch64-apple-darwin"
# shellcheck disable=SC2016 # the stand-in's own variables, expanded when it runs
printf '#!/bin/sh\necho "hangar 9.9.9"\necho "hangar-ran $*" >> "${STUB_LOG:-/dev/null}"\n[ "${STUB_APP_FAIL:-0}" = 0 ] || { [ "$1 $2" != "app install" ] || exit 1; }\n' > "$rel/hangar-aarch64-apple-darwin/hangar"
chmod +x "$rel/hangar-aarch64-apple-darwin/hangar"
(cd "$rel" && tar -czf "$T" hangar-aarch64-apple-darwin)
if command -v shasum >/dev/null 2>&1; then sum="shasum -a 256"; else sum="sha256sum"; fi
(cd "$rel" && $sum "$T" > "$T.sha256")
echo '{"mediaType":"application/vnd.dev.sigstore.bundle.v0.3+json"}' > "$rel/$T.sigstore.json"
cp "$rel/$T" "$work/good.tar.gz"

# The same for Linux ARM64, in a release of its own (and one without it, as a release made before
# that build existed).
L=hangar-aarch64-unknown-linux-gnu.tar.gz
rel_arm="$work/release-arm"
mkdir -p "$rel_arm/hangar-aarch64-unknown-linux-gnu" "$work/release-old"
printf '#!/bin/sh\necho "hangar 9.9.9 arm"\n' > "$rel_arm/hangar-aarch64-unknown-linux-gnu/hangar"
chmod +x "$rel_arm/hangar-aarch64-unknown-linux-gnu/hangar"
(cd "$rel_arm" && tar -czf "$L" hangar-aarch64-unknown-linux-gnu && $sum "$L" > "$L.sha256")
echo '{"mediaType":"application/vnd.dev.sigstore.bundle.v0.3+json"}' > "$rel_arm/$L.sigstore.json"

# ---- the PATH: the real tools install.sh uses, plus stand-ins ----
tools="$work/tools"
mkdir -p "$tools"
for t in sh mktemp rm mkdir install tar gzip cat cp grep shasum sha256sum perl ls wc head dirname mv tr; do
  p="$(command -v "$t" 2>/dev/null || true)"
  [ -n "$p" ] && ln -s "$p" "$tools/$t"
done
# shellcheck disable=SC2016 # the stand-in's own "$1", expanded when it runs
# The machine is Apple silicon unless STUB_OS / STUB_ARCH say otherwise.
printf '#!/bin/sh\ncase "$1" in -s) echo "${STUB_OS:-Darwin}" ;; -m) echo "${STUB_ARCH:-arm64}" ;; esac\n' > "$tools/uname"

# curl: answers /releases/latest with the tag in STUB_LATEST (as GitHub's
# redirect does), serves the release folder for any tag, records each URL.
cat > "$tools/curl" <<'STUB'
#!/bin/sh
out=""; url=""; effective=0
while [ $# -gt 0 ]; do
  case "$1" in -o) out="$2"; shift ;; -w) effective=1; shift ;; https://*) url="$1" ;; esac
  shift
done
echo "curl $url" >> "$STUB_LOG"
case "$url" in
  */releases/latest) [ "$effective" = 1 ] && printf '%s' "${url%/latest}/tag/${STUB_LATEST:-v1.2.3}"; exit 0 ;;
esac
f="$RELEASE/${url##*/}"
[ -f "$f" ] || exit 22
cat "$f" > "$out"
STUB

# gh: signed in or not (STUB_GH_AUTHED), names the latest tag (STUB_LATEST),
# serves the release folder, and answers `attestation verify` with
# STUB_VERIFY, recording its arguments. STUB_GH_OLD=1: a gh without it.
cat > "$tools/gh.stub" <<'STUB'
#!/bin/sh
case "$1 $2" in
  "auth status") [ "${STUB_GH_AUTHED:-0}" = 1 ] ;;
  "release view") echo "gh $*" >> "$STUB_LOG"; echo "${STUB_LATEST:-v1.2.3}" ;;
  "release download")
    echo "gh $*" >> "$STUB_LOG"
    dir=""; pats=""
    while [ $# -gt 0 ]; do
      case "$1" in -D) dir="$2"; shift ;; -p) pats="$pats $2"; shift ;; esac
      shift
    done
    for p in $pats; do if [ -f "$RELEASE/$p" ]; then cat "$RELEASE/$p" > "$dir/$p"; fi; done
    exit 0 ;;
  "attestation verify")
    [ "${STUB_GH_OLD:-0}" = 0 ] || { echo 'unknown command "attestation" for "gh"' >&2; exit 1; }
    [ "$3" = --help ] && { echo "      --source-ref string   Enforce that the git ref ..."; exit 0; }
    echo "gh $*" >> "$STUB_LOG"
    [ "${STUB_VERIFY:-0}" = 0 ] || { echo 'Error: verifying with issuer "sigstore.dev"' >&2; exit 1; }
    ;;
  *) exit 2 ;;
esac
STUB
# getconf: the C library, glibc 2.35 unless STUB_GLIBC says otherwise (`none`: musl, which has no such answer).
# shellcheck disable=SC2016 # the stand-in's own variables, expanded when it runs
printf '#!/bin/sh\n[ "${STUB_GLIBC:-2.35}" != none ] || exit 1\necho "glibc ${STUB_GLIBC:-2.35}"\n' > "$tools/getconf"
# install: STUB_INSTALL_FAIL=1 writes half the file and fails, as a full disk or a kill does.
mv "$tools/install" "$tools/install.real"
# shellcheck disable=SC2016 # the stand-in's own variables, expanded when it runs
printf '#!/bin/sh\nif [ "${STUB_INSTALL_FAIL:-0}" = 1 ]; then for last; do :; done; head -c 5 "$3" > "$last"; exit 1; fi\nexec "$(dirname "$0")/install.real" "$@"\n' > "$tools/install"
chmod +x "$tools/uname" "$tools/curl" "$tools/gh.stub" "$tools/getconf" "$tools/install"

# run NAME EXPECTED_EXIT [VAR=value ...]: install.sh with that environment.
# `gh=1` puts the stand-in gh on the PATH.
run() {
  case_name="$1"; want="$2"; shift 2
  case_dir="$work/case-$case_name"
  mkdir -p "$case_dir/bin" "$case_dir/home" "$case_dir/path"
  for t in "$tools"/*; do ln -s "$t" "$case_dir/path/$(basename "$t")"; done
  rm -f "$case_dir/path/gh.stub"
  for kv in "$@"; do if [ "$kv" = gh=1 ]; then ln -s "$tools/gh.stub" "$case_dir/path/gh"; fi; done
  : > "$case_dir/log"
  # STUB_PREINSTALL=1: an earlier working hangar is already there.
  for kv in "$@"; do
    if [ "$kv" = STUB_PREINSTALL=1 ]; then printf '#!/bin/sh\necho "hangar 0.0.1"\n' > "$case_dir/bin/hangar"; chmod +x "$case_dir/bin/hangar"; fi
  done
  # STUB_APP=1: the menu bar app is already installed.
  for kv in "$@"; do
    if [ "$kv" = STUB_APP=1 ]; then mkdir -p "$case_dir/home/Applications/Hangar.app"; fi
  done
  set +e
  env -i PATH="$case_dir/path" HOME="$case_dir/home" RELEASE="$rel" STUB_LOG="$case_dir/log" \
    HANGAR_INSTALL_DIR="$case_dir/bin" "$@" sh "$here/install.sh" > "$case_dir/out" 2> "$case_dir/err"
  got=$?
  set -e
  if [ "$got" != "$want" ]; then
    echo "FAIL $case_name: exit $got, wanted $want"; sed 's/^/  | /' "$case_dir/err"; failures=$((failures + 1))
  fi
}
ok() { if ! eval "$2"; then echo "FAIL $case_name: $1"; failures=$((failures + 1)); fi; }
installed() { [ -x "$case_dir/bin/hangar" ]; }
says() { cat "$case_dir/out" "$case_dir/err" | grep -q -- "$1"; }
logged() { grep -q -- "$1" "$case_dir/log"; }
VERIFY="attestation verify $T --repo hangar-ops/hangar --bundle $T.sigstore.json --signer-workflow hangar-ops/hangar/.github/workflows/release.yml"

run verified 0 gh=1 STUB_GH_AUTHED=1
ok "installed" installed
ok "says verified, naming the tag" "says 'Provenance verified: .* for v1.2.3'"
ok "no warning" "! says WARNING"
ok "resolves the latest tag first" "logged 'gh release view -R hangar-ops/hangar'"
ok "downloads that tag, bundle included" "logged 'release download v1.2.3 -R hangar-ops/hangar -p $T -p $T.sha256 -p $T.sigstore.json'"
ok "verifies against the bundle: release workflow, that tag, GitHub's runners" \
  "logged '$VERIFY --source-ref refs/tags/v1.2.3 --deny-self-hosted-runners'"

run refused 1 gh=1 STUB_GH_AUTHED=1 STUB_VERIFY=1
ok "nothing installed" "! installed"
ok "says why" "says 'could not verify that $T was built'"
ok "shows gh's error" "says 'verifying with issuer'"
run refused-allowed 1 gh=1 STUB_VERIFY=1 HANGAR_ALLOW_UNVERIFIED=1
ok "a failed check is never overridden" "! installed"

run old-gh 1 gh=1 STUB_GH_OLD=1
ok "nothing installed" "! installed"
ok "says to upgrade gh" "says 'too old to check where this build came from.*upgrade it'"
# shellcheck disable=SC2016 # expanded by ok's eval
ok "downloads nothing" '[ ! -s "$case_dir/log" ]'
run old-gh-allowed 1 gh=1 STUB_GH_OLD=1 HANGAR_ALLOW_UNVERIFIED=1
ok "still refused: gh is there, so it must check" "! installed"

run signed-out 0 gh=1
ok "installed" installed
ok "resolves the latest tag through its redirect" "logged 'curl https://github.com/hangar-ops/hangar/releases/latest'"
ok "downloads that tag's files with curl" "logged 'curl https://github.com/hangar-ops/hangar/releases/download/v1.2.3/$T.sigstore.json'"
ok "still verifies, offline, pinned to the tag" "logged '--source-ref refs/tags/v1.2.3'"

run no-gh 1
ok "nothing installed" "! installed"
ok "says how to go on" "says 'HANGAR_ALLOW_UNVERIFIED=1'"
# shellcheck disable=SC2016 # expanded by ok's eval
ok "downloads nothing" '[ ! -s "$case_dir/log" ]'

run no-gh-allowed 0 HANGAR_ALLOW_UNVERIFIED=1
ok "installed" installed
ok "warns that only the checksum was checked" "says 'WARNING: HANGAR_ALLOW_UNVERIFIED=1: only the checksum'"

run pinned 0 gh=1 HANGAR_VERSION=v9.9.9
ok "downloads that release" "logged 'curl https://github.com/hangar-ops/hangar/releases/download/v9.9.9/$T'"
ok "pins its tag" "logged '--source-ref refs/tags/v9.9.9'"
ok "never asks for the latest" "! logged 'releases/latest'"

# v0.1.0 was signed before the repository moved: its attestation is checked under the old name,
# and its archive must also be the published one (pinned), which this test's stand-in is not.
run moved 1 gh=1 HANGAR_VERSION=v0.1.0
ok "the release made before the repository moved verifies under its old name" \
  "logged 'attestation verify $T --repo pecsorabs/hangar --bundle $T.sigstore.json --signer-workflow pecsorabs/hangar/.github/workflows/release.yml --source-ref refs/tags/v0.1.0'"
ok "and is still downloaded from the repository's current name" "logged 'releases/download/v0.1.0/$T'"
ok "an archive that is not the published v0.1.0 is refused" "says 'is not the published v0.1.0 archive'"
ok "nothing installed" "! installed"
run moved-unverified 1 HANGAR_VERSION=v0.1.0 HANGAR_ALLOW_UNVERIFIED=1
ok "the pin holds without gh too" "says 'is not the published v0.1.0 archive' && ! installed"
for moved_tag in v0.1.1 v0.1.2; do
  run "moved-$moved_tag" 1 gh=1 HANGAR_VERSION=$moved_tag
  ok "$moved_tag verifies under the name the repository had when it was released" \
    "logged 'attestation verify $T --repo PawanSikawat/hangar --bundle $T.sigstore.json --signer-workflow PawanSikawat/hangar/.github/workflows/release.yml --source-ref refs/tags/$moved_tag'"
  ok "$moved_tag is still downloaded from the repository's current name" "logged 'releases/download/$moved_tag/$T'"
  ok "an archive that is not the published $moved_tag is refused" "says 'is not the published $moved_tag archive' && ! installed"
  run "moved-$moved_tag-unverified" 1 HANGAR_VERSION=$moved_tag HANGAR_ALLOW_UNVERIFIED=1
  ok "the $moved_tag pin holds without gh too" "says 'is not the published $moved_tag archive' && ! installed"
done
# The published archive itself is accepted: a copy of install.sh pins this test's stand-in
# archive as v0.1.1's, so the accepting side of the pin runs too.
pinned="$work/pinned"; mkdir -p "$pinned/scripts"
stub_sum="$($sum "$rel/$T")"; stub_sum="${stub_sum%% *}"
sed "s/0ad83932218e61fb570c5ed422cd0fb77eeb5145c923de2732d1ed6948ca342e/$stub_sum/" "$here/install.sh" > "$pinned/install.sh"
grep -q "$stub_sum" "$pinned/install.sh" || { echo "FAIL pinned: the v0.1.1 pin was not found in install.sh"; failures=$((failures + 1)); }
real_here="$here"; here="$pinned"
run moved-v0.1.1-published 0 gh=1 HANGAR_VERSION=v0.1.1
ok "the published v0.1.1 archive is installed" "installed && logged '--repo PawanSikawat/hangar'"
run moved-v0.1.1-published-unverified 0 HANGAR_VERSION=v0.1.1 HANGAR_ALLOW_UNVERIFIED=1
ok "and without gh, on its pin and checksum" "installed"
here="$real_here"
run moved-own-repo-v0.1.2 0 gh=1 HANGAR_VERSION=v0.1.2 HANGAR_REPO=someone/hangar
ok "a repository named by HANGAR_REPO checks v0.1.2 under its own name, unpinned" "logged '--repo someone/hangar' && ! logged 'PawanSikawat' && installed"
run moved-latest 1 gh=1 STUB_LATEST=v0.1.2
ok "the latest release resolving to v0.1.2 is still checked under the old name and pinned" "logged '--repo PawanSikawat/hangar' && says 'is not the published v0.1.2 archive' && ! installed"
run moved-v0.1.3 0 gh=1 HANGAR_VERSION=v0.1.3
ok "the first release after the move verifies under the current name" "logged '--repo hangar-ops/hangar' && ! logged 'PawanSikawat' && installed"
run moved-other 0 gh=1 HANGAR_VERSION=v9.9.9
ok "any later release verifies under the current name" "logged '--repo hangar-ops/hangar'"
run moved-spelling 0 gh=1 HANGAR_VERSION=v0.1.00
ok "only v0.1.0 itself is the old one" "logged '--repo hangar-ops/hangar' && ! logged 'pecsorabs' && ! logged 'PawanSikawat'"
run moved-own-repo 0 gh=1 HANGAR_VERSION=v0.1.0 HANGAR_REPO=someone/hangar
ok "a repository named by HANGAR_REPO is checked under its own name, unpinned" "logged '--repo someone/hangar' && ! logged 'pecsorabs' && installed"

# Linux on ARM (#52): aarch64 and arm64 are the same machine; 32-bit ARM has no build.
for arch in aarch64 arm64; do
  run "linux-$arch" 0 gh=1 STUB_GH_AUTHED=1 RELEASE="$rel_arm" STUB_OS=Linux STUB_ARCH=$arch
  ok "$arch installs the aarch64 Linux build" "installed && says 'Installed hangar 9.9.9 arm'"
  ok "downloads that archive, its checksum and bundle" "logged 'release download v1.2.3 -R hangar-ops/hangar -p $L -p $L.sha256 -p $L.sigstore.json'"
  ok "verifies its provenance like the others" "logged 'attestation verify $L --repo hangar-ops/hangar --bundle $L.sigstore.json' && logged '--source-ref refs/tags/v1.2.3'"
done
run linux-arm-unverified 0 RELEASE="$rel_arm" STUB_OS=Linux STUB_ARCH=aarch64 HANGAR_ALLOW_UNVERIFIED=1
ok "without gh the checksum is still checked, from the release's file" "installed && logged 'curl https://github.com/hangar-ops/hangar/releases/download/v1.2.3/$L.sha256'"
# A release made before the ARM build: said plainly, nothing installed, never unverified.
for authed in 0 1; do
  run "linux-arm-old-release-$authed" 1 gh=1 STUB_GH_AUTHED=$authed RELEASE="$work/release-old" STUB_OS=Linux STUB_ARCH=aarch64
  ok "nothing installed" "! installed"
  ok "says the release has no build for this machine" "says 'aarch64-unknown-linux-gnu'"
done
run linux-arm-old-release-unverified 1 RELEASE="$work/release-old" STUB_OS=Linux STUB_ARCH=aarch64 HANGAR_ALLOW_UNVERIFIED=1
ok "nothing installed, and why" "! installed && says 'may not include a build for aarch64-unknown-linux-gnu'"
run linux-arm-v0-1-0 1 gh=1 RELEASE="$work/release-old" STUB_OS=Linux STUB_ARCH=aarch64 HANGAR_VERSION=v0.1.0
ok "v0.1.0 has no ARM build: refused" "! installed && says 'build from source'"
for arch in armv7l armv6l armv8l armhf; do
  run "linux-$arch" 1 gh=1 STUB_OS=Linux STUB_ARCH=$arch
  ok "$arch is refused, pointing to a source build" "! installed && says '32-bit ARM' && says 'build from source: cargo install'"
  # shellcheck disable=SC2016 # expanded by ok's eval
  ok "downloads nothing" '[ ! -s "$case_dir/log" ]'
done
run linux-other 1 gh=1 STUB_OS=Linux STUB_ARCH=riscv64
ok "another CPU still has no binary" "! installed && says 'no release binary for Linux riscv64'"
# A changed ARM archive fails its checksum.
cp "$rel_arm/$L" "$work/good-arm.tar.gz"
printf x >> "$rel_arm/$L"
run linux-arm-tampered 1 gh=1 RELEASE="$rel_arm" STUB_OS=Linux STUB_ARCH=aarch64
ok "a changed ARM archive fails its checksum" "! installed && says 'checksum mismatch'"
cp "$work/good-arm.tar.gz" "$rel_arm/$L"

# The C library (T13-F004): the Linux builds need glibc 2.35+, said before anything is downloaded.
for libc in none 2.31 2.34 1.9; do
  run "libc-refused-$libc" 1 gh=1 STUB_GH_AUTHED=1 RELEASE="$rel_arm" STUB_OS=Linux STUB_ARCH=aarch64 STUB_GLIBC=$libc
  ok "nothing installed" "! installed"
  ok "says glibc 2.35 and a source build" "says 'glibc 2.35' && says 'build from source: cargo install'"
  # shellcheck disable=SC2016 # expanded by ok's eval
  ok "downloads nothing" '[ ! -s "$case_dir/log" ]'
done
for libc in 2.35 2.36 2.100 3.0; do
  run "libc-ok-$libc" 0 gh=1 STUB_GH_AUTHED=1 RELEASE="$rel_arm" STUB_OS=Linux STUB_ARCH=aarch64 STUB_GLIBC=$libc
  ok "glibc $libc installs" installed
done
# macOS never asks for a C library.
run libc-mac 0 gh=1 STUB_GH_AUTHED=1 STUB_GLIBC=none
ok "installed on a Mac" installed

# A build that cannot run here is found before it replaces anything (T13-F004), and a copy that stops
# half way never replaces the working one (T06-F008).
mkdir -p "$work/release-bad/hangar-aarch64-apple-darwin"
printf '#!/bin/sh\necho "loader: GLIBC_2.38 not found" >&2\nexit 1\n' > "$work/release-bad/hangar-aarch64-apple-darwin/hangar"
chmod +x "$work/release-bad/hangar-aarch64-apple-darwin/hangar"
(cd "$work/release-bad" && tar -czf "$T" hangar-aarch64-apple-darwin && $sum "$T" > "$T.sha256")
echo '{}' > "$work/release-bad/$T.sigstore.json"
run unrunnable 1 gh=1 STUB_GH_AUTHED=1 RELEASE="$work/release-bad" STUB_PREINSTALL=1
ok "says it cannot run here, naming the C library, and that nothing was installed" "says 'cannot run on this machine' && says 'Nothing was installed'"
# shellcheck disable=SC2016 # expanded by ok's eval
ok "the earlier hangar is untouched" '"$case_dir/bin/hangar" --version | grep -q 0.0.1'
run unrunnable-fresh 1 gh=1 STUB_GH_AUTHED=1 RELEASE="$work/release-bad"
ok "nothing installed" "! installed"

run interrupted 1 gh=1 STUB_GH_AUTHED=1 STUB_PREINSTALL=1 STUB_INSTALL_FAIL=1
# shellcheck disable=SC2016 # expanded by ok's eval
ok "the earlier hangar still runs" '"$case_dir/bin/hangar" --version | grep -q 0.0.1'
# shellcheck disable=SC2016 # expanded by ok's eval
ok "no half-written file is left beside it" '[ "$(ls -A "$case_dir/bin" | wc -l | tr -d " ")" = 1 ]'
run upgrade 0 gh=1 STUB_GH_AUTHED=1 STUB_PREINSTALL=1
# shellcheck disable=SC2016 # expanded by ok's eval
ok "an upgrade replaces it, leaving nothing else" '"$case_dir/bin/hangar" --version | grep -q 9.9.9 && [ "$(ls -A "$case_dir/bin" | wc -l | tr -d " ")" = 1 ]'

run odd-tag 1 gh=1 'STUB_LATEST=v1;rm'
ok "nothing installed" "! installed"
ok "says why" "says 'unexpected release tag'"
run not-a-version 1 gh=1 HANGAR_VERSION=main
ok "nothing installed" "! installed"

run other-repo 0 gh=1 HANGAR_REPO=someone/hangar
ok "warns" "says 'not the official repository'"
ok "checks against that repository's workflow" "logged '--repo someone/hangar --bundle $T.sigstore.json --signer-workflow someone/hangar/.github/workflows/release.yml'"

# A changed tarball: its checksum no longer matches.
printf x >> "$rel/$T"
run tampered 1 gh=1
ok "nothing installed" "! installed"
ok "says checksum" "says 'checksum mismatch'"
cp "$work/good.tar.gz" "$rel/$T"

# A release without a bundle, or an empty one: refused before anything is installed.
mv "$rel/$T.sigstore.json" "$work/bundle"
run no-bundle 1 gh=1
ok "nothing installed" "! installed"
ok "says why" "says 'provenance bundle'"
run no-bundle-gh 1 gh=1 STUB_GH_AUTHED=1
ok "nothing installed" "! installed"
ok "says why" "says 'no provenance bundle'"
: > "$rel/$T.sigstore.json"
run empty-bundle 1 gh=1
ok "nothing installed" "! installed"
rm "$rel/$T.sigstore.json"
run allowed-no-bundle 0 HANGAR_ALLOW_UNVERIFIED=1
ok "without gh, checksum only: no bundle needed" installed
ok "never asks for it" "! logged sigstore"
mv "$work/bundle" "$rel/$T.sigstore.json"

# A relative install folder means the folder the owner stood in, not the installer's temp folder.
rm -rf "$work/rel-cwd"; mkdir -p "$work/rel-cwd"
here_cwd="$PWD"
cd "$work/rel-cwd"
run relative-dir 0 gh=1 STUB_GH_AUTHED=1 HANGAR_INSTALL_DIR=rel/bin
ok "installed under the owner's folder" "[ -x '$work/rel-cwd/rel/bin/hangar' ]"
ok "names the absolute path" "says '$work/rel-cwd/rel/bin/hangar'"
cd "$here_cwd"

# The menu bar app (#91): never installed unasked; an installed one is rebuilt, and a failed rebuild never fails the install.
run app-absent 0 gh=1 STUB_GH_AUTHED=1
ok "installed" installed
ok "one hint line" "says 'Optional, on macOS: a menu bar app with a capture shortcut:  hangar app install'"
ok "never runs the app install" "! logged 'hangar-ran app'"
run app-present 0 gh=1 STUB_GH_AUTHED=1 STUB_APP=1
ok "rebuilds only the installed app" "logged 'hangar-ran app install --if-installed' && says 'Updating the menu bar app'"
ok "no hint when it is there" "! says 'Optional, on macOS'"
run app-failed 0 gh=1 STUB_GH_AUTHED=1 STUB_APP=1 STUB_APP_FAIL=1
ok "the binary is installed all the same" "installed && says 'Installed hangar 9.9.9'"
ok "says the app was not updated and what to run" "says 'The menu bar app was not updated' && says 'hangar app install'"
run app-linux 0 gh=1 STUB_GH_AUTHED=1 RELEASE="$rel_arm" STUB_OS=Linux STUB_ARCH=aarch64 STUB_APP=1
ok "Linux never hears of it" "! says 'menu bar' && ! logged 'hangar-ran app'"

# An archive whose hangar is a symlink: never installed, even when it checks out.
mkdir -p "$work/evil/hangar-aarch64-apple-darwin"
ln -s /bin/sh "$work/evil/hangar-aarch64-apple-darwin/hangar"
(cd "$work/evil" && tar -czf "$rel/$T" hangar-aarch64-apple-darwin)
(cd "$rel" && $sum "$T" > "$T.sha256")
run symlink 1 gh=1
ok "nothing installed" "! installed"
ok "says why" "says 'not a regular file'"

if [ "$failures" -gt 0 ]; then
  echo "install.sh: $failures check(s) failed"
  exit 1
fi
echo "install.sh: every check passed"
