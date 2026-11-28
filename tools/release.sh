#!/usr/bin/env bash
# Makes a release: sets VERSION in the workspace Cargo.toml (the one source of truth)
# and the extension's metadata.json, turns CHANGELOG.md's "Unreleased" section into
# "VERSION - today", sets the RPM spec's Version and adds RPM and Debian changelog
# entries, dates the AppStream release, commits, and tags vVERSION. Nothing is pushed.
# Usage: tools/release.sh VERSION      e.g. tools/release.sh 1.0.0
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${1:?usage: tools/release.sh VERSION (e.g. 1.0.1)}"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "VERSION must look like 1.2.3" >&2; exit 2; }
cd "$ROOT"
[[ -z "$(git status --porcelain)" ]] || { echo "commit or stash your changes first" >&2; exit 1; }
git rev-parse -q --verify "refs/tags/v$VERSION" >/dev/null && { echo "v$VERSION exists" >&2; exit 1; }
grep -q '^## \[Unreleased\]' CHANGELOG.md || { echo "CHANGELOG.md has no [Unreleased] section" >&2; exit 1; }

TODAY="$(date +%F)"
# Cargo.toml ([workspace.package] version) and Cargo.lock.
sed -i "/^\[workspace.package\]/,/^\[/s/^version = \".*\"/version = \"$VERSION\"/" Cargo.toml
cargo update --workspace --offline --quiet
# The extension (the RPM sets it too; this keeps a dev install right).
sed -i "s/\"version-name\": \"[^\"]*\"/\"version-name\": \"$VERSION\"/" extension/metadata.json

# CHANGELOG.md: the Unreleased notes become this release (an existing section for
# VERSION, written ahead, is kept and dated instead).
python3 -I - "$VERSION" "$TODAY" <<'PY'
import re, sys
version, today = sys.argv[1], sys.argv[2]
text = open("CHANGELOG.md").read()
if f"## [{version}]" in text:
    text = text.replace(f"## [{version}]\n", f"## [{version}] - {today}\n", 1)
else:
    text = text.replace("## [Unreleased]\n", f"## [Unreleased]\n\n## [{version}] - {today}\n", 1)
open("CHANGELOG.md", "w").write(text)
PY

# The RPM spec's Version.
sed -i "s/^Version:\( *\).*/Version:\1$VERSION/" packaging/rpm/pointeur.spec

# The packager, for the changelog entries: debian/control's Maintainer.
MAINTAINER="$(sed -n 's/^Maintainer: //p' debian/control)"

# Debian: a changelog entry for the release (the packages' own revision is 1); one
# written ahead is kept and dated now.
python3 -I - "$VERSION" "$MAINTAINER" <<'PY'
import email.utils, re, sys
version, maintainer = sys.argv[1:]
path = "debian/changelog"
text = open(path).read()
trailer = f" -- {maintainer}  {email.utils.formatdate(localtime=True)}"
if text.startswith(f"pointeur ({version}-1)"):
    text = re.sub(r"^ -- .*$", trailer, text, count=1, flags=re.M)
else:
    text = (f"pointeur ({version}-1) unstable; urgency=medium\n\n"
            f"  * Release {version}; see CHANGELOG.md.\n\n{trailer}\n\n") + text
open(path, "w").write(text)
PY

# AppStream: the release entry (written ahead in the metainfo) gets today's date.
grep -q "<release version=\"$VERSION\"" data/net.sevenportals.Pointeur.Preferences.metainfo.xml ||
  { echo "add a <release version=\"$VERSION\"> entry to the metainfo first" >&2; exit 1; }
sed -i "s|<release version=\"$VERSION\" date=\"[^\"]*\"|<release version=\"$VERSION\" date=\"$TODAY\"|" \
  data/net.sevenportals.Pointeur.Preferences.metainfo.xml

# RPM changelog: one entry per release, pointing at CHANGELOG.md.
python3 -I - "$VERSION" "$MAINTAINER" <<'PY'
import datetime, sys
version, author = sys.argv[1], sys.argv[2]
spec = "packaging/rpm/pointeur.spec"
text = open(spec).read()
day = datetime.date.today().strftime("%a %b %d %Y")
entry = f"* {day} {author} - {version}-1\n- Release {version}; see CHANGELOG.md.\n\n"
text = text.replace("%changelog\n", "%changelog\n" + entry, 1)
open(spec, "w").write(text)
PY

git add Cargo.toml Cargo.lock extension/metadata.json CHANGELOG.md packaging/rpm/pointeur.spec debian/changelog \
  data/net.sevenportals.Pointeur.Preferences.metainfo.xml
git commit -q -m "Release $VERSION"
git tag -a "v$VERSION" -m "Pointeur $VERSION"
echo "Tagged v$VERSION. Build: packaging/rpm/build.sh, packaging/deb/build.sh"
echo "Push (CI then builds the packages for the GitHub release): git push && git push --tags"
