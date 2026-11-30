#!/bin/sh
set -eu

usage() {
  cat <<'EOF'
Usage: install.sh [--version VERSION] [--dir DIRECTORY]

Install hexstrike from a GitHub release.
Environment: HEXSTRIKE_VERSION sets the default version.
EOF
}

VERSION=${HEXSTRIKE_VERSION:-}
INSTALL_DIR=/usr/local/bin

while [ "$#" -gt 0 ]; do
  case "$1" in
    --version)
      [ "$#" -ge 2 ] || { echo "install.sh: --version requires a value" >&2; exit 1; }
      VERSION=$2
      shift 2
      ;;
    --dir)
      [ "$#" -ge 2 ] || { echo "install.sh: --dir requires a value" >&2; exit 1; }
      INSTALL_DIR=$2
      shift 2
      ;;
    --help)
      usage
      exit 0
      ;;
    *)
      echo "install.sh: unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

case "$(uname -s)" in
  Darwin) OS=macos ;;
  Linux) OS=linux ;;
  *) echo "install.sh: unsupported operating system: $(uname -s)" >&2; exit 1 ;;
esac

case "$(uname -m)" in
  arm64|aarch64) ARCH=aarch64 ;;
  x86_64|amd64) ARCH=x86_64 ;;
  *) echo "install.sh: unsupported CPU architecture: $(uname -m)" >&2; exit 1 ;;
esac

if [ "$OS" = macos ]; then
  TARGET=${ARCH}-apple-darwin
else
  TARGET=${ARCH}-unknown-linux-musl
fi

if [ -z "$VERSION" ]; then
  VERSION=$(curl -fsSL https://api.github.com/repos/liusc45/hexstrike-ai-rs/releases/latest | sed -n 's/.*"tag_name":[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)
fi
VERSION=${VERSION#v}
[ -n "$VERSION" ] || { echo "install.sh: could not determine a release version" >&2; exit 1; }

TAG=v$VERSION
ARCHIVE=hexstrike-${VERSION}-${TARGET}.tar.gz
BASE_URL=https://github.com/liusc45/hexstrike-ai-rs/releases/download/$TAG
TMP_DIR=$(mktemp -d "${TMPDIR:-/tmp}/hexstrike.XXXXXX")
trap 'rm -rf "$TMP_DIR"' EXIT HUP INT TERM

curl -fsSL "$BASE_URL/$ARCHIVE" -o "$TMP_DIR/$ARCHIVE"
curl -fsSL "$BASE_URL/SHA256SUMS" -o "$TMP_DIR/SHA256SUMS"
EXPECTED=$(awk -v file="$ARCHIVE" '$2 == file { print $1 }' "$TMP_DIR/SHA256SUMS")
[ -n "$EXPECTED" ] || { echo "install.sh: $ARCHIVE is missing from SHA256SUMS" >&2; exit 1; }
if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL=$(sha256sum "$TMP_DIR/$ARCHIVE" | awk '{ print $1 }')
elif command -v shasum >/dev/null 2>&1; then
  ACTUAL=$(shasum -a 256 "$TMP_DIR/$ARCHIVE" | awk '{ print $1 }')
else
  echo "install.sh: sha256sum or shasum is required" >&2
  exit 1
fi
[ "$ACTUAL" = "$EXPECTED" ] || { echo "install.sh: checksum verification failed for $ARCHIVE" >&2; exit 1; }

tar -xzf "$TMP_DIR/$ARCHIVE" -C "$TMP_DIR" hexstrike
if [ ! -d "$INSTALL_DIR" ]; then
  PARENT=$INSTALL_DIR
  while [ ! -d "$PARENT" ]; do
    PARENT=$(dirname "$PARENT")
  done
  if [ -w "$PARENT" ]; then
    mkdir -p "$INSTALL_DIR"
  else
    sudo mkdir -p "$INSTALL_DIR"
  fi
fi
SUDO=
[ -w "$INSTALL_DIR" ] || SUDO=sudo
$SUDO install -m 0755 "$TMP_DIR/hexstrike" "$INSTALL_DIR/hexstrike"
"$INSTALL_DIR/hexstrike" --version
