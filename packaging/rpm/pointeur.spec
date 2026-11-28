# Pointeur, for Fedora. Follows the Fedora Rust packaging guidelines for applications
# with vendored dependencies (rust2rpm --vendor). Built locally and in CI by
# packaging/rpm/build.sh; the release tarballs are on GitHub.
# SPDX-License-Identifier: Apache-2.0

%global app_id net.sevenportals.Pointeur
%global uuid pointeur@sevenportals.net
# Between releases, packaging/rpm/build.sh passes the git snapshot as the release
# (0.<commits>.git<hash>); a release build is release 1.
%{!?pkg_release: %global pkg_release 1}

Name:           pointeur
Version:        1.0.0
Release:        %{pkg_release}%{?dist}
Summary:        Spotlight, magnifier and laser for presentation remotes

# Pointeur: Apache-2.0; files derived from Projecteur's reverse engineering: MIT.
SourceLicense:  Apache-2.0 AND MIT
# With the bundled crates (LICENSE.dependencies, from %%cargo_license_summary):
License:        %{shrink:
    Apache-2.0 AND MIT AND ISC AND Unicode-3.0 AND Unlicense AND
    (Apache-2.0 OR MIT) AND
    (Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT) AND
    (MIT OR Apache-2.0 OR LGPL-2.1-or-later) AND
    (Unlicense OR MIT)
    }
URL:            https://pointeur.sevenportals.net
VCS:            git:https://github.com/vrodionov/Pointeur
Source0:        https://github.com/vrodionov/Pointeur/archive/v%{version}/Pointeur-%{version}.tar.gz
# The crates from Cargo.lock (cargo vendor), attached to each GitHub release.
Source1:        https://github.com/vrodionov/Pointeur/releases/download/v%{version}/Pointeur-%{version}-vendor.tar.xz

ExclusiveArch:  %{rust_arches}

BuildRequires:  cargo-rpm-macros >= 26
BuildRequires:  make
BuildRequires:  pkgconfig(gtk4) >= 4.10
BuildRequires:  pkgconfig(libadwaita-1) >= 1.7
BuildRequires:  gettext >= 0.21
BuildRequires:  desktop-file-utils
BuildRequires:  libappstream-glib
BuildRequires:  systemd-rpm-macros
# The extension's own tests.
BuildRequires:  gjs

Requires:       gnome-shell >= 50
Requires:       hicolor-icon-theme
# The tray icon in GNOME.
Recommends:     gnome-shell-extension-appindicator

%description
Pointeur turns a presentation remote (Logitech Spotlight, over its USB
receiver or Bluetooth) into an on-screen pointer for GNOME: hold the top
button and the screen dims around a spotlight that follows your hand. A
double-click switches between a spotlight, a magnifier, a laser dot and a
highlighted rectangle. A presentation timer vibrates the remote at the times
you choose.

The package contains a user service (pointeurd), a GNOME Shell extension that
draws the pointer, a preferences app, and udev rules that let the logged-in
user read supported remotes.

%prep
%autosetup -n Pointeur-%{version} -p1 -a1
%cargo_prep -v vendor

%build
# Shown in About and logged by pointeurd: 1.0.0, or 1.0.0-0.3.git1a2b3c4.
%if "%{pkg_release}" == "1"
export POINTEUR_VERSION=%{version}
%else
export POINTEUR_VERSION=%{version}-%{pkg_release}
%endif
export POINTEUR_LOCALEDIR=%{_datadir}/locale
%cargo_build
%make_build data PREFIX=%{_prefix}
%{cargo_license_summary}
%{cargo_license} > LICENSE.dependencies
%{cargo_vendor_manifest}

%install
%make_install PREFIX=%{_prefix} MANDIR=%{_mandir} SYSCONFDIR=%{_sysconfdir} \
    UDEVRULESDIR=%{_udevrulesdir} LIBDIR_USER=%{_userunitdir} TARGETDIR=target/rpm
%find_lang %{name}

%check
export POINTEUR_LOCALEDIR=%{_datadir}/locale
%cargo_test
make check-data
desktop-file-validate %{buildroot}%{_datadir}/applications/%{app_id}.Preferences.desktop
desktop-file-validate %{buildroot}%{_sysconfdir}/xdg/autostart/%{app_id}.Daemon.desktop
appstream-util validate-relax --nonet %{buildroot}%{_metainfodir}/%{app_id}.Preferences.metainfo.xml

%post
%systemd_user_post pointeurd.service
# Lets the logged-in user read an already-connected remote, without re-plugging it.
udevadm trigger --subsystem-match=hidraw --subsystem-match=input --action=change >/dev/null 2>&1 || :

%preun
%systemd_user_preun pointeurd.service

%postun
# On upgrade, the running services restart with the new pointeurd.
%systemd_user_postun_with_restart pointeurd.service

%files -f %{name}.lang
%license LICENSE THIRD_PARTY_NOTICES.md LICENSE.dependencies cargo-vendor.txt
%doc README.md CHANGELOG.md
%{_bindir}/pointeurd
%{_bindir}/pointeur-prefs
%{_mandir}/man1/pointeurd.1*
%{_mandir}/man1/pointeur-prefs.1*
%{_userunitdir}/pointeurd.service
%config(noreplace) %{_sysconfdir}/xdg/autostart/%{app_id}.Daemon.desktop
%{_udevrulesdir}/70-pointeur.rules
%{_datadir}/applications/%{app_id}.Preferences.desktop
%{_metainfodir}/%{app_id}.Preferences.metainfo.xml
%{_datadir}/glib-2.0/schemas/%{app_id}.gschema.xml
%{_datadir}/dbus-1/services/%{app_id}.service
%{_datadir}/dbus-1/services/%{app_id}.Preferences.service
%{_datadir}/icons/hicolor/scalable/apps/%{app_id}.svg
%{_datadir}/icons/hicolor/symbolic/apps/%{app_id}-symbolic.svg
%{_datadir}/gnome-shell/extensions/%{uuid}/

# tools/release.sh adds a %%changelog entry for each release.
%changelog
* Fri Nov 27 2026 Valentin Rodionov <1922226+vrodionov@users.noreply.github.com> - 1.0.0-1
- Release 1.0.0; see CHANGELOG.md.

