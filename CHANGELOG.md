# Changelog

All notable changes to Pointeur. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/). `tools/release.sh` turns "Unreleased" into
a release.

## [Unreleased]

## [1.0.0] - 2026-11-27

The first release, for GNOME 50 and 51 (Fedora 45, Ubuntu 26.04 LTS, Debian testing),
with the Logitech Spotlight.

### Pointing
- Four pointing modes, cycled with a double-click of the top button: **Spotlight**
  (the screen dims around the pointer), **Magnifier** (a live, sharpened lens),
  **Laser** (a red or green dot with a glow) and **Squarelight** (a bright rectangle:
  a fixed size, or a region drawn with two holds of the top button or with the mouse).
- The pointer shows exactly while the top button is held, also when held still.
- Each mode has its own look; the dimming can be the same in every mode.
- Direct pointer motion: while the remote points, Pointeur moves the pointer itself,
  with no acceleration lag, at a speed set per mode (or the same in every mode).
  GNOME's own mouse settings are left alone.
- Drawn by GNOME Shell: shows over full-screen slideshows, in screen shares and
  recordings. A pointer switched on from the tray works with a mouse (clicks reach the
  apps), e.g. in video calls.

### Presentation timer
- A presentation duration with an optional end signal (two long buzzes), vibration
  reminders, and overtime counting after the end. Starts at the first press of the
  top button or Next. Shown live in the tray and in the preferences.

### Presenter
- Battery level and low-battery notice, device details, vibration strength.
- Works alongside Solaar and key remappers such as keyd.

### Languages
- English, Russian and French; the language follows GNOME's.

### Install
- Packages for Fedora (RPM) and Ubuntu and Debian (deb), and `make install` from
  source. AppStream metadata for software centers.

### Preferences and tray
- A GNOME app (GTK 4, libadwaita) with Pointer, Timer and Presenter tabs; a tray menu
  (with GNOME's AppIndicator extension) for modes, the timer and quick toggles.
