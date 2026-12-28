#!/bin/sh
# Install the hangar binary from a GitHub release, after checking its SHA-256
# and where it was built (#12): the release's attestation must say this exact
# file came from this repository's release workflow, for this release's tag,
# on GitHub's own runners. The check runs offline against the attestation
# bundle shipped with the release, so the GitHub CLI need not be signed in.
#
#   sh install.sh                     # the latest release, into ~/.local/bin
#   HANGAR_VERSION=v0.2.0 sh install.sh
#   HANGAR_INSTALL_DIR=/usr/local/bin sh install.sh
#   HANGAR_ALLOW_UNVERIFIED=1 sh install.sh   # without the GitHub CLI: checksum only
#
#   curl -fsSL https://github.com/PawanSikawat/hangar/releases/latest/download/install.sh | sh
#
# With a signed-in GitHub CLI downloads go through it; otherwise curl. Piping
# this into sh runs it unread: to read it first, download it, then sh install.sh.
set -eu

REPO="${HANGAR_REPO:-PawanSikawat/hangar}"
VERSION="${HANGAR_VERSION:-latest}"
DEST="${HANGAR_INSTALL_DIR:-$HOME/.local/bin}"
# The install happens from a temporary folder, so a relative folder means where the owner stands now.
case "$DEST" in /*) ;; *) DEST="$PWD/${DEST#./}" ;; esac

fail() { echo "install.sh: $*" >&2; exit 1; }
[ -n "${HANGAR_REPO:-}" ] && echo "install.sh: installing from $REPO (HANGAR_REPO), not the official repository" >&2

case "$(uname -s)/$(uname -m)" in
  Darwin/arm64)  target=aarch64-apple-darwin ;;
  Darwin/x86_64) target=x86_64-apple-darwin ;;
  Linux/x86_64)  target=x86_64-unknown-linux-gnu ;;
  Linux/aarch64 | Linux/arm64) target=aarch64-unknown-linux-gnu ;;
  Linux/armv[0-9]* | Linux/armhf) fail "32-bit ARM ($(uname -m)) is not supported: Hangar publishes no release binary for it; build from source: cargo install --git https://github.com/$REPO hangar" ;;
  *) fail "no release binary for $(uname -s) $(uname -m); build from source: cargo install --git https://github.com/$REPO hangar" ;;
esac
# The Linux builds link the system C library, built on Ubuntu 22.04: glibc 2.35 or newer. Said
# before anything is downloaded, not by the loader after the install (musl, such as Alpine, has none).
case "$target" in
  *-linux-gnu)
    libc="$(getconf GNU_LIBC_VERSION 2>/dev/null || true)"
    libc="${libc#glibc }"
    case "$libc" in
      [0-9]*.[0-9]*) major="${libc%%.*}"; minor="${libc#*.}"; minor="${minor%%[!0-9]*}" ;;
      *) major=0; minor=0 ;;
    esac
    if [ "$major" -lt 2 ] || { [ "$major" -eq 2 ] && [ "$minor" -lt 35 ]; }; then
      fail "the Linux release needs glibc 2.35 or newer (this machine: ${libc:-no glibc, perhaps musl}); build from source: cargo install --git https://github.com/$REPO hangar"
    fi
    ;;
esac
asset="hangar-$target.tar.gz"
bundle="$asset.sigstore.json"

# Without the GitHub CLI nothing can check where a build came from: someone
# able to replace the release's files could replace the checksum too.
have_gh=0
command -v gh >/dev/null 2>&1 && have_gh=1
if [ "$have_gh" = 0 ] && [ "${HANGAR_ALLOW_UNVERIFIED:-}" != 1 ]; then
  fail "the GitHub CLI (gh) is needed to check where this build came from: install it (https://cli.github.com) and run install.sh again, or set HANGAR_ALLOW_UNVERIFIED=1 to install with only the checksum checked"
fi
# A gh too old to check is told apart from a check that fails: the first
# means upgrading gh, the second that the build is not what it claims.
if [ "$have_gh" = 1 ] && ! gh attestation verify --help 2>/dev/null | grep -q -- --source-ref; then
  fail "your GitHub CLI is too old to check where this build came from ('gh attestation verify --source-ref'; see gh --version): upgrade it and run install.sh again"
fi

tmp="$(mktemp -d)"
staged=""
trap 'rm -rf "$tmp"; [ -z "$staged" ] || rm -f "$staged"' EXIT
trap 'exit 130' INT TERM HUP

signed_in=0
[ "$have_gh" = 1 ] && gh auth status >/dev/null 2>&1 && signed_in=1
get() { curl --proto '=https' --tlsv1.2 -fsSL "$@"; }

# The release's tag, resolved once: the files come from it and the check pins
# it, so an older release's genuine files cannot stand in for a newer one.
if [ "$VERSION" != latest ]; then
  tag="$VERSION"
elif [ "$signed_in" = 1 ]; then
  tag="$(gh release view -R "$REPO" --json tagName -q .tagName)" || fail "could not find the latest release of $REPO"
else
  where="$(get -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest")" \
    || fail "could not find the latest release; for a private repository, install and sign in to the GitHub CLI (gh auth login) first"
  tag="${where##*/releases/tag/}"
fi
case "$tag" in
  v[0-9]*) ;;
  *) fail "unexpected release tag '$tag'" ;;
esac
case "$tag" in
  *[!A-Za-z0-9._-]*) fail "unexpected release tag '$tag'" ;;
esac

if [ "$signed_in" = 1 ]; then
  gh release download "$tag" -R "$REPO" -p "$asset" -p "$asset.sha256" -p "$bundle" -D "$tmp" \
    || fail "could not download $asset from release $tag: that release may not include a build for $target; nothing was installed"
  [ -s "$tmp/$asset" ] && [ -s "$tmp/$asset.sha256" ] \
    || fail "release $tag has no $asset (or its checksum): it was published without a build for $target; try a newer release, or build from source: cargo install --git https://github.com/$REPO hangar. Nothing was installed"
else
  url="https://github.com/$REPO/releases/download/$tag"
  get "$url/$asset" -o "$tmp/$asset" || fail "could not download $asset from release $tag: that release may not include a build for $target; for a private repository, install and sign in to the GitHub CLI (gh auth login) first; or build from source: cargo install --git https://github.com/$REPO hangar"
  get "$url/$asset.sha256" -o "$tmp/$asset.sha256" || fail "could not download the checksum"
  # The bundle is needed only to check it, which needs gh.
  if [ "$have_gh" = 1 ]; then
    get "$url/$bundle" -o "$tmp/$bundle" || fail "could not download the provenance bundle ($bundle)"
  fi
fi
if [ "$have_gh" = 1 ]; then
  [ -s "$tmp/$bundle" ] || fail "release $tag has no provenance bundle ($bundle); nothing was installed"
fi

cd "$tmp"
if command -v shasum >/dev/null 2>&1; then
  shasum -a 256 -c "$asset.sha256" >/dev/null || fail "checksum mismatch; nothing was installed"
else
  sha256sum -c "$asset.sha256" >/dev/null || fail "checksum mismatch; nothing was installed"
fi

# v0.1.0 was released before the repository moved from pecsorabs/hangar, and was signed under
# that name. Its three archives are also pinned here, so its check never rests on a name this
# repository no longer holds.
moved=0
if [ -z "${HANGAR_REPO:-}" ] && [ "$tag" = v0.1.0 ]; then moved=1; fi
if [ "$have_gh" = 1 ]; then
  signer="$REPO"
  if [ "$moved" = 1 ]; then signer=pecsorabs/hangar; fi
  gh attestation verify "$asset" --repo "$signer" --bundle "$bundle" \
    --signer-workflow "$signer/.github/workflows/release.yml" --source-ref "refs/tags/$tag" \
    --deny-self-hosted-runners >/dev/null 2>verify.err \
    || { cat verify.err >&2; fail "could not verify that $asset was built by $signer's release workflow for $tag (changed since, or from another release); nothing was installed"; }
  echo "Provenance verified: $asset was built by $signer's release workflow for $tag."
fi
if [ "$moved" = 1 ]; then
  case "$asset" in
    hangar-aarch64-apple-darwin.tar.gz) want=3ee643d408210764d83a716eef3d0dfeb1ab35572f61c32396e627fcb01b28fd ;;
    hangar-x86_64-apple-darwin.tar.gz) want=23b4809145b603e7133c5db24e8c66dfe26ca33c8c0e0c3bfa5d52590d74553e ;;
    hangar-x86_64-unknown-linux-gnu.tar.gz) want=c4ca3a868be5fade1c9f57626922cf72097b99bfce6ffed7ed939ae832abfb97 ;;
    *) want="" ;;
  esac
  if command -v shasum >/dev/null 2>&1; then have="$(shasum -a 256 "$asset")"; else have="$(sha256sum "$asset")"; fi
  have="${have%% *}"
  [ -n "$want" ] && [ "$have" = "$want" ] || fail "$asset is not the published v0.1.0 archive; nothing was installed"
fi
if [ "$have_gh" != 1 ]; then
  echo "install.sh: WARNING: HANGAR_ALLOW_UNVERIFIED=1: only the checksum was checked, not where this build came from." >&2
fi

# Only the binary is taken from the archive, and only as a regular file.
tar -xzf "$asset" "hangar-$target/hangar"
bin="hangar-$target/hangar"
[ -f "$bin" ] && [ ! -L "$bin" ] || fail "the archive's hangar is not a regular file; nothing was installed"
# It must run here before it replaces anything: a build the C library cannot load fails now.
version="$("$bin" --version 2>&1)" \
  || fail "the downloaded hangar cannot run on this machine ($version); it may need a newer C library (glibc 2.35+); build from source: cargo install --git https://github.com/$REPO hangar. Nothing was installed"
# Copied beside the old one and moved over it, so a stop half way leaves the working hangar as it was.
mkdir -p "$DEST"
staged="$DEST/.hangar.new.$$"
install -m 755 "$bin" "$staged" || fail "could not write $staged (disk full?); the installed hangar, if any, is unchanged"
mv -f "$staged" "$DEST/hangar" || fail "could not replace $DEST/hangar; the installed hangar, if any, is unchanged"
staged=""
[ -x "$DEST/hangar" ] || fail "hangar is not at $DEST/hangar after the install"

echo "Installed $version to $DEST/hangar"
case ":$PATH:" in
  *":$DEST:"*) ;;
  *) echo "Add $DEST to your PATH, e.g.: export PATH=\"$DEST:\$PATH\"" ;;
esac
# The macOS menu bar app is never installed unasked: an installed one is rebuilt for this version (it is built on
# this Mac, so it needs the Command Line Tools), and otherwise one line says it exists.
if [ "$(uname -s)" = Darwin ]; then
  if [ -d "$HOME/Applications/Hangar.app" ]; then
    echo "Updating the menu bar app to this version..."
    "$DEST/hangar" app install --if-installed \
      || echo "The menu bar app was not updated (see above). It keeps working with the version it has; run \`hangar app install\` to try again."
  else
    echo "Optional, on macOS: a menu bar app with a capture shortcut:  hangar app install"
  fi
fi
echo
echo "Try everything on a demo home (offline, no AI-tool calls):  hangar test"
echo "Then start your own:                                        hangar init && hangar serve --open"
