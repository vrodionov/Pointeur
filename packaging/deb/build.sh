#!/usr/bin/env bash
# Builds the Pointeur .deb (and its source package) in a throwaway container, offline,
# from tools/dist.sh's tarballs of the committed tree: the orig tarball plus the
# orig-vendor component (the crates). Runs the package's checks and lintian.
# Output: target/packages/<distro>/
# Usage: packaging/deb/build.sh [ubuntu:26.04|debian:testing]   (default: ubuntu:26.04)
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
IMAGE="${1:-ubuntu:26.04}"
case "$IMAGE" in
  ubuntu:*) TAG="ubuntu${IMAGE#ubuntu:}"; SUITE=resolute ;;
  debian:testing) TAG=debian; SUITE=unstable ;;
  *) echo "unknown target $IMAGE" >&2; exit 2 ;;
esac
read -r VERSION RELEASE < <("$ROOT/tools/dist.sh" | tail -1)
# Debian versions: 1.0.0 for a release; a snapshot sorts before it, 1.0.0~0.3.git1a2b3c4.
if [[ "$RELEASE" == 1 ]]; then UPSTREAM="$VERSION"; else UPSTREAM="$VERSION~$RELEASE"; fi
DEBVERSION="$UPSTREAM-1~$TAG"
echo "building pointeur $DEBVERSION on $IMAGE" >&2

WORK="$ROOT/target/deb-work/$TAG"
OUT="$ROOT/target/packages/$TAG"
[[ -d "$WORK" ]] && podman unshare rm -rf "$WORK"
mkdir -p "$WORK" "$OUT"
cp "$ROOT/target/dist/Pointeur-$VERSION.tar.gz" "$WORK/pointeur_$UPSTREAM.orig.tar.gz"
cp "$ROOT/target/dist/Pointeur-$VERSION-vendor.tar.xz" "$WORK/pointeur_$UPSTREAM.orig-vendor.tar.xz"

podman run --rm -v "$WORK:/work:Z" "docker.io/library/$IMAGE" bash -euc '
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq && apt-get install -y -qq --no-install-recommends \
    build-essential devscripts equivs lintian ca-certificates >/dev/null
  cd /work
  mkdir src && tar -xzf pointeur_'"$UPSTREAM"'.orig.tar.gz -C src --strip-components=1
  mkdir src/vendor && tar -xJf pointeur_'"$UPSTREAM"'.orig-vendor.tar.xz -C src/vendor --strip-components=1
  cd src
  # This build'"'"'s version: a changelog entry on top of the release one.
  MAINT="$(sed -n "s/^Maintainer: //p" debian/control)"
  DEBFULLNAME="${MAINT% <*}" DEBEMAIL="$(echo "$MAINT" | sed "s/.*<\(.*\)>/\1/")" \
    dch -b -v "'"$DEBVERSION"'" -D '"$SUITE"' "Build for '"$IMAGE"'." >/dev/null
  mk-build-deps -i -r -t "apt-get -y -qq --no-install-recommends" debian/control >/dev/null
  dpkg-buildpackage -us -uc >/work/build.log 2>&1 || { tail -60 /work/build.log; exit 1; }
  cd /work && lintian --pedantic --suppress-tags-from-file src/debian/lintian-suppressed \
    *.changes 2>&1 | grep -v "^N:" | tail -25 || true
'
rm -f "$OUT"/*
cp "$WORK"/*.deb "$WORK"/*.dsc "$WORK"/*.debian.tar.* "$WORK"/*.orig*.tar.* "$OUT/" 2>/dev/null
ls -1 "$OUT"
