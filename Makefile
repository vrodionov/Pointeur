# Pointeur: build, test and install. Used as is by the RPM spec (packaging/rpm),
# debian/rules and source installs (README). Cargo does the building; this file knows
# where every file goes.
#
#   make                       build (release)
#   make check                 tests: Rust, the extension's logic (gjs), translations,
#                              desktop entries and AppStream metadata
#   make install               install (PREFIX=/usr/local by default; DESTDIR for
#                              packaging). Give `make` and `make install` the same
#                              PREFIX: the translations' location is built in.
#   sudo make post-install     after a source install: compile the settings schema,
#                              refresh icons, reload udev rules (packages do this with
#                              triggers)
#   make uninstall
#
# SPDX-License-Identifier: Apache-2.0

APP_ID      := net.sevenportals.Pointeur
UUID        := pointeur@sevenportals.net

PREFIX      ?= /usr/local
BINDIR      ?= $(PREFIX)/bin
DATADIR     ?= $(PREFIX)/share
LIBDIR_USER ?= $(PREFIX)/lib/systemd/user
LOCALEDIR   ?= $(DATADIR)/locale
MANDIR      ?= $(DATADIR)/man
# System configuration lives in /etc even for /usr/local installs.
ifeq ($(PREFIX),/usr)
SYSCONFDIR  ?= /etc
UDEVRULESDIR ?= /usr/lib/udev/rules.d
else
SYSCONFDIR  ?= /etc
UDEVRULESDIR ?= /etc/udev/rules.d
endif

CARGO       ?= cargo
CARGOFLAGS  ?= --release --locked
TARGETDIR   ?= target/release

# The version: the workspace's, unless the packaging passes a fuller one
# (e.g. 1.0.0-0.3.git1a2b3c4 between releases).
VERSION     := $(shell sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
POINTEUR_VERSION ?= $(VERSION)
LANGUAGES   := $(shell grep -v -e '^[#]' -e '^[[:space:]]*$$' po/LINGUAS)

EXTENSION_DIR := $(DATADIR)/gnome-shell/extensions/$(UUID)
BUILD       := build

.PHONY: all build binaries data check check-data install post-install uninstall clean

all: build

build: binaries data

# The two programs. Packages may build them their own way (the RPM uses Fedora's
# cargo macros) with the same two variables, then run `make data`.
binaries:
	POINTEUR_LOCALEDIR=$(LOCALEDIR) POINTEUR_VERSION=$(POINTEUR_VERSION) \
		$(CARGO) build $(CARGOFLAGS) -p pointeurd -p pointeur-prefs

# Everything else that is generated: translated launcher and metadata, compiled
# translations, the extension's metadata with the version.
data:
	@mkdir -p $(BUILD)
	msgfmt --desktop --template=data/$(APP_ID).Preferences.desktop -d po \
		-o $(BUILD)/$(APP_ID).Preferences.desktop
	msgfmt --xml --template=data/$(APP_ID).Preferences.metainfo.xml -d po \
		-o $(BUILD)/$(APP_ID).Preferences.metainfo.xml
	for lang in $(LANGUAGES); do \
		mkdir -p $(BUILD)/locale/$$lang/LC_MESSAGES; \
		msgfmt --check -o $(BUILD)/locale/$$lang/LC_MESSAGES/pointeur.mo po/$$lang.po; \
	done
	sed 's/"version-name": "[^"]*"/"version-name": "$(VERSION)"/' extension/metadata.json \
		> $(BUILD)/metadata.json

check: build check-data
	POINTEUR_LOCALEDIR=$(LOCALEDIR) $(CARGO) test $(CARGOFLAGS) --workspace

# The checks that need no Rust toolchain (packages run their own cargo tests).
check-data: data
	@if command -v gjs >/dev/null; then gjs -m extension/tests/pointing.test.js; \
		else echo "gjs not found: extension tests skipped"; fi
	tools/update-po.sh --check
	@if command -v desktop-file-validate >/dev/null; then \
		desktop-file-validate $(BUILD)/$(APP_ID).Preferences.desktop; \
		desktop-file-validate data/autostart/$(APP_ID).Daemon.desktop; fi
	@if command -v appstreamcli >/dev/null; then \
		appstreamcli validate --no-net --explain $(BUILD)/$(APP_ID).Preferences.metainfo.xml; fi

install:
	install -Dm755 $(TARGETDIR)/pointeurd       $(DESTDIR)$(BINDIR)/pointeurd
	install -Dm755 $(TARGETDIR)/pointeur-prefs  $(DESTDIR)$(BINDIR)/pointeur-prefs
	install -Dm644 data/man/pointeurd.1         $(DESTDIR)$(MANDIR)/man1/pointeurd.1
	install -Dm644 data/man/pointeur-prefs.1    $(DESTDIR)$(MANDIR)/man1/pointeur-prefs.1
	# Service files name the installed binaries.
	install -d $(DESTDIR)$(LIBDIR_USER) $(DESTDIR)$(DATADIR)/dbus-1/services
	sed 's|@BINDIR@|$(BINDIR)|g' data/systemd/pointeurd.service.in \
		> $(DESTDIR)$(LIBDIR_USER)/pointeurd.service
	for f in data/dbus/*.service.in; do \
		sed 's|@BINDIR@|$(BINDIR)|g' $$f > $(DESTDIR)$(DATADIR)/dbus-1/services/$$(basename $$f .in); \
	done
	install -Dm644 data/autostart/$(APP_ID).Daemon.desktop \
		$(DESTDIR)$(SYSCONFDIR)/xdg/autostart/$(APP_ID).Daemon.desktop
	install -Dm644 data/udev/70-pointeur.rules  $(DESTDIR)$(UDEVRULESDIR)/70-pointeur.rules
	install -Dm644 data/$(APP_ID).gschema.xml   $(DESTDIR)$(DATADIR)/glib-2.0/schemas/$(APP_ID).gschema.xml
	install -Dm644 $(BUILD)/$(APP_ID).Preferences.desktop \
		$(DESTDIR)$(DATADIR)/applications/$(APP_ID).Preferences.desktop
	install -Dm644 $(BUILD)/$(APP_ID).Preferences.metainfo.xml \
		$(DESTDIR)$(DATADIR)/metainfo/$(APP_ID).Preferences.metainfo.xml
	install -Dm644 data/icons/hicolor/scalable/apps/$(APP_ID).svg \
		$(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/$(APP_ID).svg
	install -Dm644 data/icons/hicolor/symbolic/apps/$(APP_ID)-symbolic.svg \
		$(DESTDIR)$(DATADIR)/icons/hicolor/symbolic/apps/$(APP_ID)-symbolic.svg
	install -Dm644 $(BUILD)/metadata.json $(DESTDIR)$(EXTENSION_DIR)/metadata.json
	for f in extension/*.js; do \
		install -Dm644 $$f $(DESTDIR)$(EXTENSION_DIR)/$$(basename $$f); \
	done
	for lang in $(LANGUAGES); do \
		install -Dm644 $(BUILD)/locale/$$lang/LC_MESSAGES/pointeur.mo \
			$(DESTDIR)$(LOCALEDIR)/$$lang/LC_MESSAGES/pointeur.mo; \
	done

post-install:
	glib-compile-schemas $(DATADIR)/glib-2.0/schemas
	-gtk4-update-icon-cache -q -t -f $(DATADIR)/icons/hicolor
	-udevadm control --reload-rules
	-udevadm trigger --subsystem-match=input --subsystem-match=hidraw --action=change
	@echo "Log out and back in once to start Pointeur (its GNOME Shell extension loads at login)."

uninstall:
	rm -f $(DESTDIR)$(BINDIR)/pointeurd $(DESTDIR)$(BINDIR)/pointeur-prefs
	rm -f $(DESTDIR)$(MANDIR)/man1/pointeurd.1 $(DESTDIR)$(MANDIR)/man1/pointeur-prefs.1
	rm -f $(DESTDIR)$(LIBDIR_USER)/pointeurd.service
	rm -f $(DESTDIR)$(SYSCONFDIR)/xdg/autostart/$(APP_ID).Daemon.desktop
	rm -f $(DESTDIR)$(UDEVRULESDIR)/70-pointeur.rules
	rm -f $(DESTDIR)$(DATADIR)/glib-2.0/schemas/$(APP_ID).gschema.xml
	rm -f $(DESTDIR)$(DATADIR)/dbus-1/services/$(APP_ID).service
	rm -f $(DESTDIR)$(DATADIR)/dbus-1/services/$(APP_ID).Preferences.service
	rm -f $(DESTDIR)$(DATADIR)/applications/$(APP_ID).Preferences.desktop
	rm -f $(DESTDIR)$(DATADIR)/metainfo/$(APP_ID).Preferences.metainfo.xml
	rm -f $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/$(APP_ID).svg
	rm -f $(DESTDIR)$(DATADIR)/icons/hicolor/symbolic/apps/$(APP_ID)-symbolic.svg
	rm -rf $(DESTDIR)$(EXTENSION_DIR)
	for lang in $(LANGUAGES); do rm -f $(DESTDIR)$(LOCALEDIR)/$$lang/LC_MESSAGES/pointeur.mo; done

clean:
	$(CARGO) clean
	rm -rf $(BUILD)
