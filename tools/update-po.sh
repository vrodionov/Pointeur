#!/usr/bin/env bash
# Extracts Pointeur's translatable strings into po/pointeur.pot and updates the
# translations listed in po/LINGUAS. With --check, only validates the catalogs.
# See po/README.md. SPDX-License-Identifier: Apache-2.0
set -euo pipefail
# gettext 1.0 asks git for file dates and complains about our paths: harmless, hidden.
exec 2> >(grep -v "^vc-mtime" >&2)

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
POT=po/pointeur.pot
VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)"
langs() { grep -v -e '^#' -e '^\s*$' po/LINGUAS || true; }

# Every string marked in the Rust code must be in the template: xgettext doesn't look
# into macro calls (glib::clone! blocks), so strings there are silently left out.
check_marked() {
  python3 -I - "$POT" $(find crates -name '*.rs' | sort) <<'PY'
import re, sys
pot = open(sys.argv[1]).read()
ids = {"".join(re.findall(r'"((?:[^"\\]|\\.)*)"', m.group(1)))
       for m in re.finditer(r'^msgid ((?:"(?:[^"\\]|\\.)*"\n?)+)', pot, re.M)}
missing = sorted({m.group(1) for f in sys.argv[2:]
                  for m in re.finditer(r'\b(?:gettext|ngettext|n_)\(\s*"((?:[^"\\]|\\.)*)"', open(f).read())}
                 - ids)
for m in missing:
    print(f"not in {sys.argv[1]} (in a macro? run tools/update-po.sh): {m}", file=sys.stderr)
sys.exit(1 if missing else 0)
PY
}

if [[ "${1:-}" == --check ]]; then
  check_marked
  for lang in $(langs); do
    msgfmt --check --statistics -o /dev/null "po/$lang.po"
  done
  exit 0
fi

COMMON=(--from-code=UTF-8 --add-comments=Translators --sort-by-file
        --package-name=pointeur --package-version="$VERSION"
        --msgid-bugs-address=https://github.com/vrodionov/Pointeur/issues)
TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT

# Rust: gettext, ngettext, pgettext, and n_ (marks table entries).
xgettext "${COMMON[@]}" -L Rust -k -kgettext -kngettext:1,2 -kpgettext:1c,2 -kn_ \
  -o "$TMP/rust.pot" $(find crates -name '*.rs' | sort)
# The GNOME Shell extension: _().
xgettext "${COMMON[@]}" -L JavaScript -k -k_ -o "$TMP/js.pot" $(git ls-files 'extension/*.js')
# The app launcher: Name, GenericName, Comment, Keywords.
xgettext "${COMMON[@]}" -L Desktop -o "$TMP/desktop.pot" data/net.sevenportals.Pointeur.Preferences.desktop
# The AppStream metadata (app stores): summary, description, captions, release notes.
xgettext "${COMMON[@]}" -o "$TMP/metainfo.pot" data/net.sevenportals.Pointeur.Preferences.metainfo.xml

msgcat --use-first --sort-by-file -o "$POT" "$TMP"/*.pot
sed -i 's/^"Content-Type: text\/plain; charset=CHARSET\\n"/"Content-Type: text\/plain; charset=UTF-8\\n"/' "$POT"
echo "$POT: $(grep -c '^msgid ' "$POT") strings"
check_marked

for lang in $(langs); do
  msgmerge --quiet --update --backup=none "po/$lang.po" "$POT"
  msgfmt --check --statistics -o /dev/null "po/$lang.po"
done
