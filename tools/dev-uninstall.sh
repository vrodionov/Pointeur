#!/usr/bin/env bash
# Removes what tools/dev-install.sh put in your home directory, so a system package
# (RPM/DEB) is what runs. User-level files would otherwise take priority over it.
#
#   --reset-first-run   also forget that the extension was ever enabled on this account
#                       (marker file + GNOME's enabled-extensions entry), so the package
#                       goes through the first-run path: pointeurd enabling it.
#
# Leaves settings (dconf) and the udev rule in /etc alone; see the summary at the end.
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail

UUID=pointeur@sevenportals.net
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
CONFIG="${XDG_CONFIG_HOME:-$HOME/.config}"
STATE="${XDG_STATE_HOME:-$HOME/.local/state}"
BIN="$HOME/.local/bin"
RESET=false
[[ "${1:-}" == "--reset-first-run" ]] && RESET=true

removed=()
rm_one() { if [[ -e "$1" || -L "$1" ]]; then rm -f "$1"; removed+=("$1"); fi; }

# Service first, so nothing restarts what we remove.
if [[ -f "$CONFIG/systemd/user/pointeurd.service" ]]; then
  systemctl --user disable --now pointeurd.service >/dev/null 2>&1 || true
  rm_one "$CONFIG/systemd/user/pointeurd.service"
  systemctl --user daemon-reload
fi

rm_one "$BIN/pointeurd"
rm_one "$BIN/pointeur-prefs"
rm_one "$DATA/gnome-shell/extensions/$UUID"
rm_one "$DATA/applications/net.sevenportals.Pointeur.Preferences.desktop"
rm_one "$DATA/dbus-1/services/net.sevenportals.Pointeur.service"
rm_one "$DATA/dbus-1/services/net.sevenportals.Pointeur.Preferences.service"
rm_one "$DATA/icons/hicolor/symbolic/apps/net.sevenportals.Pointeur-symbolic.svg"
rm_one "$DATA/icons/hicolor/scalable/apps/net.sevenportals.Pointeur.svg"
# An older dev-install.sh created this cache; left behind, it points GTK and GNOME Shell
# at the icon files just removed, so Pointeur's packaged icons show up blank.
if grep -qas 'sevenportals' "$DATA/icons/hicolor/icon-theme.cache"; then
  rm_one "$DATA/icons/hicolor/icon-theme.cache"
fi
busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus ReloadConfig \
  >/dev/null 2>&1 || true

SCHEMAS="$DATA/glib-2.0/schemas"
if [[ -f "$SCHEMAS/net.sevenportals.Pointeur.gschema.xml" ]]; then
  rm_one "$SCHEMAS/net.sevenportals.Pointeur.gschema.xml"
  if compgen -G "$SCHEMAS/*.gschema.xml" >/dev/null; then
    glib-compile-schemas "$SCHEMAS"
  else
    rm -f "$SCHEMAS/gschemas.compiled"
  fi
fi

if $RESET; then
  # Takes the UUID out of org.gnome.shell enabled-extensions (GNOME edits its own list).
  gnome-extensions disable "$UUID" >/dev/null 2>&1 || true
  rm_one "$STATE/pointeur/extension-enabled-once"
fi

echo "Removed:"
printf '  %s\n' "${removed[@]:-(nothing)}"
cat <<EOF

Left in place:
  - your Pointeur settings (dconf, /net/sevenportals/Pointeur/)
  - /etc/udev/rules.d/70-pointeur.rules, if you installed it by hand: it overrides the
    package's copy. Remove it with: sudo rm /etc/udev/rules.d/70-pointeur.rules
  - the extension stays loaded in the running GNOME Shell until you log out
EOF
