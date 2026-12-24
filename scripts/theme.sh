#!/bin/sh
# Verify the bundled default theme and unpack it for rust-embed.
# Both CI and build.rs call this so builds need no theme repository access.
set -eu

cd "$(dirname "$0")/.."
# read returns 1 at EOF, which is also what a pin file without a trailing
# newline produces; the fields are set either way. Unguarded, set -e would exit
# here silently and build.rs would report only the empty output.
read -r TAG SHA <web-theme.pin || true
[ -n "${TAG:-}" ] && [ -n "${SHA:-}" ] ||
  { echo "web-theme.pin must hold '<tag> <sha256>'" >&2; exit 1; }
DEST=target/theme
ARCHIVE=web-theme.tar.gz

if command -v sha256sum >/dev/null 2>&1; then
  GOT=$(sha256sum "$ARCHIVE" | cut -d' ' -f1)
else
  GOT=$(shasum -a 256 "$ARCHIVE" | cut -d' ' -f1)
fi
if [ "$GOT" != "$SHA" ]; then
  echo "theme $TAG hashes to $GOT, not the $SHA that web-theme.pin names" >&2
  echo "update web-theme.tar.gz and web-theme.pin together" >&2
  exit 1
fi

if [ -f "$DEST/.pin" ] && [ -f "$DEST/dist/index.html" ] && [ -f "$DEST/theme.json" ] &&
   [ "$(cat "$DEST/.pin")" = "$TAG $SHA" ]; then
  exit 0
fi

# Verify the new bundle before moving an existing build out of the way.
mkdir -p target
STAGING=$(mktemp -d target/theme-staging.XXXXXX)
tar xzf "$ARCHIVE" -C "$STAGING"

# The archive is an installable theme directory, the same layout frontend.rs
# reads from disk. Without it the hub would embed nothing.
if [ ! -f "$STAGING/dist/index.html" ] || [ ! -f "$STAGING/theme.json" ]; then
  echo "theme $TAG unpacked without dist/index.html and theme.json" >&2
  exit 1
fi

printf '%s %s\n' "$TAG" "$SHA" >"$STAGING/.pin"
if [ -e "$DEST" ]; then
  BACKUP=$(mktemp -d target/theme-previous.XXXXXX)
  mv "$DEST" "$BACKUP/theme"
  echo "previous default theme preserved in $BACKUP/theme"
fi
mv "$STAGING" "$DEST"
echo "default theme $TAG unpacked into $DEST"
