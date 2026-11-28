#!/usr/bin/env bash
# Makes the source tarballs that the packages build from, into target/dist/:
#   Pointeur-VERSION.tar.gz         the committed tree (HEAD), as GitHub's own
#                                   archive of tag vVERSION (prefix Pointeur-VERSION/)
#   Pointeur-VERSION-vendor.tar.xz  the crates from Cargo.lock (vendor/), so packages
#                                   build offline; attached to each GitHub release
# Prints the release to use: 1 at the commit tagged vVERSION, otherwise a snapshot
# that sorts before it, 0.<commits since the last tag>.git<hash>.
# Usage: tools/dist.sh     SPDX-License-Identifier: Apache-2.0
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml")"
if [[ "$(git -C "$ROOT" tag --points-at HEAD)" == *"v$VERSION"* ]]; then
  RELEASE=1
else
  LAST_TAG="$(git -C "$ROOT" describe --tags --abbrev=0 2>/dev/null || true)"
  SINCE="$(git -C "$ROOT" rev-list --count ${LAST_TAG:+$LAST_TAG..}HEAD)"
  RELEASE="0.$SINCE.git$(git -C "$ROOT" rev-parse --short=7 HEAD)"
fi
if [[ -n "$(git -C "$ROOT" status --porcelain -- . ':!target' ':!build')" ]]; then
  echo "note: uncommitted changes are NOT in the tarball (it is made from HEAD)" >&2
fi

NAME="Pointeur-$VERSION"
OUT="$ROOT/target/dist"
mkdir -p "$OUT"
git -C "$ROOT" archive --format=tar.gz --prefix="$NAME/" -o "$OUT/$NAME.tar.gz" HEAD

STAGE="$(mktemp -d)"; trap 'rm -rf "$STAGE"' EXIT
tar -xzf "$OUT/$NAME.tar.gz" -C "$STAGE"
( cd "$STAGE/$NAME" && cargo vendor --locked --quiet vendor >/dev/null )
# Reproducible: fixed order, owner and dates.
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$(git -C "$ROOT" log -1 --format=%ct)" \
  -C "$STAGE/$NAME" -cJf "$OUT/$NAME-vendor.tar.xz" vendor

echo "$VERSION $RELEASE"
