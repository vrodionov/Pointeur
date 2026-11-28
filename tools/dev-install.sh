#!/usr/bin/env bash
# Development install for the current user, no packaging and no sudo:
#   - builds pointeurd and pointeur-prefs (release), installs them to ~/.local/bin/,
#     and the preferences app's launcher to ~/.local/share/applications/
#   - installs and (re)starts the systemd user service pointeurd.service
#   - compiles the GSettings schema into extension/schemas/ (the extension finds it there)
#     and into ~/.local/share/glib-2.0/schemas/ (for pointeurd, the prefs app and `gsettings`)
#   - links extension/ into ~/.local/share/gnome-shell/extensions/
#   - installs the tray and app icons into ~/.local/share/icons/
# Re-run after code changes. The udev rule is separate and needs sudo once:
#   sudo install -m 644 data/udev/70-pointeur.rules /etc/udev/rules.d/
#   sudo udevadm control --reload-rules && sudo udevadm trigger
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
UUID=pointeur@sevenportals.net
SCHEMA=net.sevenportals.Pointeur.gschema.xml
BUS_NAME=net.sevenportals.Pointeur
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
CONFIG="${XDG_CONFIG_HOME:-$HOME/.config}"
BIN="$HOME/.local/bin"
UNIT_DIR="$CONFIG/systemd/user"

# --- daemon -------------------------------------------------------------------------
# Translations from ~/.local/share/locale (the packages use /usr/share/locale).
POINTEUR_LOCALEDIR="$DATA/locale" \
  cargo build --release --quiet --manifest-path "$ROOT/Cargo.toml" -p pointeurd -p pointeur-prefs
for lang in $(grep -v -e '^#' -e '^\s*$' "$ROOT/po/LINGUAS" || true); do
  mkdir -p "$DATA/locale/$lang/LC_MESSAGES"
  msgfmt -o "$DATA/locale/$lang/LC_MESSAGES/pointeur.mo" "$ROOT/po/$lang.po"
done
mkdir -p "$BIN"
# Replace atomically, so running copies keep their old binary until restarted.
for b in pointeurd pointeur-prefs; do
  install -m 755 "$ROOT/target/release/$b" "$BIN/.$b.new"
  mv -f "$BIN/.$b.new" "$BIN/$b"
done

# --- preferences app launcher -------------------------------------------------------
DESKTOP=net.sevenportals.Pointeur.Preferences.desktop
mkdir -p "$DATA/applications"
sed "s|^Exec=.*|Exec=$BIN/pointeur-prefs|" "$ROOT/data/$DESKTOP" > "$DATA/applications/$DESKTOP"

# --- D-Bus activation (prefs app; pointeurd on demand) -------------------------------
mkdir -p "$DATA/dbus-1/services"
for f in "$ROOT"/data/dbus/*.service.in; do
  sed -e "s|@BINDIR@|$BIN|" "$f" > "$DATA/dbus-1/services/$(basename "$f" .in)"
done
busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus ReloadConfig \
  >/dev/null 2>&1 || true

# --- schema -------------------------------------------------------------------------
mkdir -p "$ROOT/extension/schemas"
cp "$ROOT/data/$SCHEMA" "$ROOT/extension/schemas/"
glib-compile-schemas --strict "$ROOT/extension/schemas"

mkdir -p "$DATA/glib-2.0/schemas"
cp "$ROOT/data/$SCHEMA" "$DATA/glib-2.0/schemas/"
glib-compile-schemas --strict "$DATA/glib-2.0/schemas"

# --- icon ---------------------------------------------------------------------------
ICON_REL=icons/hicolor/symbolic/apps/net.sevenportals.Pointeur-symbolic.svg
APP_ICON_REL=icons/hicolor/scalable/apps/net.sevenportals.Pointeur.svg
install -D -m 644 "$ROOT/data/$ICON_REL" "$DATA/$ICON_REL"
install -D -m 644 "$ROOT/data/$APP_ICON_REL" "$DATA/$APP_ICON_REL"
# No icon cache here: other apps add icons to this folder without updating a cache, and
# a stale cache hides icons (GTK scans the folder when there is none).

# --- extension ----------------------------------------------------------------------
mkdir -p "$DATA/gnome-shell/extensions"
ln -sfn "$ROOT/extension" "$DATA/gnome-shell/extensions/$UUID"

# --- service ------------------------------------------------------------------------
mkdir -p "$UNIT_DIR"
sed "s|^ExecStart=.*|ExecStart=$BIN/pointeurd|" "$ROOT/data/systemd/pointeurd.service.in" \
  > "$UNIT_DIR/pointeurd.service"
systemctl --user daemon-reload
systemctl --user enable --quiet pointeurd.service

# Is the bus name held by something other than the service (e.g. `cargo run`)?
service_pid="$(systemctl --user show -p MainPID --value pointeurd.service)"
owner_pid="$(busctl --user status "$BUS_NAME" 2>/dev/null | sed -n 's/^PID=//p' || true)"
if [[ -n "$owner_pid" && "$owner_pid" != "$service_pid" ]]; then
  service_state="NOT started: another pointeurd (PID $owner_pid) owns $BUS_NAME.
             Stop it (Ctrl+C in its terminal), then: systemctl --user restart pointeurd"
else
  systemctl --user restart pointeurd.service
  service_state="$(systemctl --user is-active pointeurd.service)"
fi

cat <<EOF
Installed:
  daemon     $BIN/pointeurd
  prefs      $BIN/pointeur-prefs ($DATA/applications/$DESKTOP)
  D-Bus      $DATA/dbus-1/services/ (activation for both)
  service    $UNIT_DIR/pointeurd.service: $service_state
  extension  $DATA/gnome-shell/extensions/$UUID -> $ROOT/extension
  schema     $DATA/glib-2.0/schemas/$SCHEMA
  icons      $DATA/$ICON_REL
             $DATA/$APP_ICON_REL

Logs: journalctl --user -u pointeurd -f
EOF

if ! gnome-extensions info "$UUID" >/dev/null 2>&1; then
  cat <<EOF

GNOME Shell doesn't know the extension yet. Load it without logging out:
Alt+F2, 'lg', paste this line, Esc:

const m = Main.extensionManager; const u = '$UUID'; m.loadExtension(m.createExtensionObject(u, Gio.File.new_for_path(GLib.get_user_data_dir() + '/gnome-shell/extensions/' + u), 2));

Then: gnome-extensions enable $UUID
EOF
else
  echo "Extension: $(gnome-extensions info "$UUID" | sed -n 's/^ *State: //p') (code changes need a re-login)"
fi
