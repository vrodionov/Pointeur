#!/usr/bin/env bash
# Builds the Pointeur RPMs (binary and source) for Fedora in a throwaway container,
# offline, from tools/dist.sh's tarballs of the committed tree. Runs the spec's checks
# and rpmlint. Output: target/packages/fedora-RELEASE/
# Usage: packaging/rpm/build.sh [fedora-release]   (default: 45)
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
FEDORA="${1:-45}"
read -r VERSION RELEASE < <("$ROOT/tools/dist.sh" | tail -1)
SPEC_VERSION="$(sed -n 's/^Version: *//p' "$ROOT/packaging/rpm/pointeur.spec")"
[[ "$SPEC_VERSION" == "$VERSION" ]] ||
  { echo "pointeur.spec has Version $SPEC_VERSION, Cargo.toml $VERSION" >&2; exit 1; }
echo "building pointeur $VERSION-$RELEASE for Fedora $FEDORA" >&2

WORK="$ROOT/target/rpm-work"
OUT="$ROOT/target/packages/fedora-$FEDORA"
# A failed rpmbuild leaves files owned by the container's user namespace.
[[ -d "$WORK" ]] && podman unshare rm -rf "$WORK"
mkdir -p "$WORK/SOURCES" "$OUT"
cp "$ROOT/target/dist/Pointeur-$VERSION.tar.gz" "$ROOT/target/dist/Pointeur-$VERSION-vendor.tar.xz" "$WORK/SOURCES/"

podman run --rm -v "$WORK:/work:Z" -v "$ROOT/packaging/rpm:/spec:ro,Z" \
  "registry.fedoraproject.org/fedora:$FEDORA" bash -euc '
  dnf -y -q install rpm-build rpmlint dnf-plugins-core >/dev/null
  dnf -y -q builddep --define "pkg_release '"$RELEASE"'" /spec/pointeur.spec >/dev/null
  # A snapshot gets its own changelog entry (releases have theirs, from release.sh).
  cp /spec/pointeur.spec /work/pointeur.spec
  if [[ "'"$RELEASE"'" != 1 ]]; then
    sed -i "/^%changelog/a * $(LC_ALL=C date "+%a %b %d %Y") Pointeur snapshot - '"$VERSION-$RELEASE"'\\n- Snapshot of the development tree.\\n" /work/pointeur.spec
  fi
  rpmbuild -ba --define "_topdir /work" --define "pkg_release '"$RELEASE"'" \
    /work/pointeur.spec >/work/rpmbuild.log 2>&1 || { tail -60 /work/rpmbuild.log; exit 1; }
  sed -n "/cargo2rpm.*license-summary/,/^+ /p" /work/rpmbuild.log | grep -v "^+" >&2 || :
  LC_ALL=C.UTF-8 rpmlint -r /spec/pointeur.rpmlintrc /work/RPMS/*/*.rpm /work/SRPMS/*.rpm 2>&1 | tail -15 || true
'
rm -f "$OUT"/*.rpm
cp "$WORK"/RPMS/*/*.rpm "$WORK"/SRPMS/*.rpm "$OUT/"
ls -1 "$OUT"/*.rpm
