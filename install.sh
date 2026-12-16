#!/bin/sh
# Install the hangar binary from a GitHub release, after checking its SHA-256.
#
#   sh install.sh                     # the latest release, into ~/.local/bin
#   HANGAR_VERSION=v0.2.0 sh install.sh
#   HANGAR_INSTALL_DIR=/usr/local/bin sh install.sh
#
# While the repository is private, downloads go through the GitHub CLI (`gh`,
# signed in with access to the repo). For a public repository, curl is enough.
# Read this script before running it; do not pipe a download into a shell.
set -eu

REPO="${HANGAR_REPO:-pecsorabs/hangar}"
VERSION="${HANGAR_VERSION:-latest}"
DEST="${HANGAR_INSTALL_DIR:-$HOME/.local/bin}"

fail() { echo "install.sh: $*" >&2; exit 1; }
[ -n "${HANGAR_REPO:-}" ] && echo "install.sh: installing from $REPO (HANGAR_REPO), not the official repository" >&2

case "$(uname -s)/$(uname -m)" in
  Darwin/arm64)  target=aarch64-apple-darwin ;;
  Darwin/x86_64) target=x86_64-apple-darwin ;;
  Linux/x86_64)  target=x86_64-unknown-linux-gnu ;;
  *) fail "no release binary for $(uname -s) $(uname -m); build from source: cargo install --git https://github.com/$REPO hangar" ;;
esac
asset="hangar-$target.tar.gz"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

if command -v gh >/dev/null 2>&1 && gh auth status >/dev/null 2>&1; then
  if [ "$VERSION" = latest ]; then
    gh release download -R "$REPO" -p "$asset" -p "$asset.sha256" -D "$tmp"
  else
    gh release download "$VERSION" -R "$REPO" -p "$asset" -p "$asset.sha256" -D "$tmp"
  fi
else
  if [ "$VERSION" = latest ]; then
    url="https://github.com/$REPO/releases/latest/download"
  else
    url="https://github.com/$REPO/releases/download/$VERSION"
  fi
  curl --proto '=https' --tlsv1.2 -fsSL "$url/$asset" -o "$tmp/$asset" || fail "download failed; for a private repository, install and sign in to the GitHub CLI (gh auth login) first"
  curl --proto '=https' --tlsv1.2 -fsSL "$url/$asset.sha256" -o "$tmp/$asset.sha256" || fail "could not download the checksum"
fi

cd "$tmp"
if command -v shasum >/dev/null 2>&1; then
  shasum -a 256 -c "$asset.sha256" >/dev/null || fail "checksum mismatch; nothing was installed"
else
  sha256sum -c "$asset.sha256" >/dev/null || fail "checksum mismatch; nothing was installed"
fi
tar -xzf "$asset"
mkdir -p "$DEST"
install -m 755 "hangar-$target/hangar" "$DEST/hangar"

echo "Installed $("$DEST/hangar" --version) to $DEST/hangar"
case ":$PATH:" in
  *":$DEST:"*) ;;
  *) echo "Add $DEST to your PATH, e.g.: export PATH=\"$DEST:\$PATH\"" ;;
esac
echo
echo "Try everything on a demo home (offline, no Claude calls):  hangar test"
echo "Then start your own:                                        hangar init && hangar serve --open"
