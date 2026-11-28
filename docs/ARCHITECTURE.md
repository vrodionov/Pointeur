# Pointeur architecture

This document is for anyone, human or agent, who changes Pointeur. It explains:

- how the parts fit together;
- where each thing lives;
- what was tried and found not to work.

Read it before a change that crosses a process boundary, the D-Bus API, the settings,
or the cursor handling.

Contents:

1. [Topology](#1-topology)
2. [Repository layout](#2-repository-layout)
3. [Build, install and packages](#3-build-install-and-packages)
4. [pointeurd](#4-pointeurd)
5. [pointeur-device](#5-pointeur-device)
6. [D-Bus interface](#6-d-bus-interface)
7. [Settings](#7-settings)
8. [GNOME Shell extension](#8-gnome-shell-extension)
9. [Preferences app](#9-preferences-app)
10. [Translations](#10-translations)
11. [GNOME facts Pointeur relies on](#11-gnome-facts-pointeur-relies-on)
12. [The Logitech Spotlight and HID++](#12-the-logitech-spotlight-and-hid)
13. [Testing](#13-testing)
14. [How to…](#14-how-to)
15. [Decisions and rejected alternatives](#15-decisions-and-rejected-alternatives)

## 1. Topology

```
                         hidraw (HID++: buttons, motion, battery, vibration)
  presenter ─────────────┬──────────────────────────────┐
  (USB receiver          │ evdev, read-only              │
   or Bluetooth)         ▼                               ▼
                    ┌──────────────────────────────────────────┐
                    │ pointeurd  (Rust, tokio; systemd user    │
                    │ service, one per graphical session)      │
                    │  pointeur-device: discovery, spot logic, │
                    │  HID++ sessions · timer · tray (SNI)     │
                    └──┬───────────────┬──────────────┬────────┘
     session D-Bus     │               │ StatusNotifierItem
     net.sevenportals. │               ▼
     Pointeur1         │        AppIndicator extension (tray)
     (state, signals)  │
           ┌───────────┴─────────────┐
           ▼                         ▼
  GNOME Shell extension        pointeur-prefs
  (GJS, inside the compositor: (Rust, GTK 4 + libadwaita)
   draws the pointer, moves
   and hides the cursor)
           │                         │
           └──────────┬──────────────┘
                      ▼
       GSettings net.sevenportals.Pointeur
       (read by all three; written by prefs, and by pointeurd for `mode`)
```

Three programs share one GSettings schema and one D-Bus interface:

- **pointeurd** owns the presenter. It finds the presenter, reads it, and decides
  *when* the pointer shows (the spot state). It also handles the double-click, runs
  the presentation timer, shows the tray icon, and keeps the extension enabled.
- **The GNOME Shell extension** decides *what* shows and *where*. It draws the
  pointer, and it hides, moves and confines the cursor. It is the only part that can
  draw over fullscreen windows and move the cursor on Wayland. It does no I/O and
  never touches devices.
- **pointeur-prefs** edits the settings and calls pointeurd for actions: Test on
  Screen, the timer, and test vibrations.

Visual settings never go over D-Bus. The extension reads them straight from
GSettings, so a change shows at once, even while pointing. D-Bus carries only state
and events.

Process lifetimes:

- pointeurd starts at login. The XDG autostart entry runs
  `systemctl --user start pointeurd.service`.
- pointeurd also starts on demand. Its D-Bus name is activatable, so opening the
  preferences after "Quit Pointeur" starts it again.
- The extension lives and dies with GNOME Shell, and stops while the screen is
  locked.
- pointeurd survives both. It watches the extension's bus name and API version (see
  [§4](#4-pointeurd)).

## 2. Repository layout

```
Cargo.toml                 workspace; [workspace.package] version = THE version
Makefile                   build, check, install: used by both packages and source installs
crates/
  pointeur-device/         library: presenter models, discovery (inotify + sysfs), evdev
                           reading, the spot state machine, slide keys from hidraw, HID++
    examples/              hidpp.rs, monitor.rs: developer tools for a connected presenter
  pointeur-dbus/           the D-Bus names, API version, client proxy; i18n helpers (gettext)
  pointeurd/               the daemon: main loop, D-Bus service, settings, modes, timer,
                           tray, notifications, desktop backend (gnome.rs)
  pointeur-prefs/          the preferences app: window, Pointer/Timer/Presenter tabs, About
extension/                 the GNOME Shell extension (plain GJS, no build step)
  tests/pointing.test.js   unit tests for the pointing logic: `gjs -m extension/tests/pointing.test.js`
data/
  net.sevenportals.Pointeur.gschema.xml           every setting, with its documentation
  net.sevenportals.Pointeur.Preferences.desktop   the launcher (DBusActivatable)
  net.sevenportals.Pointeur.Preferences.metainfo.xml   AppStream (app stores)
  autostart/…Daemon.desktop        starts pointeurd at login
  systemd/pointeurd.service.in     the user unit (@BINDIR@ filled in at install)
  dbus/*.service.in                D-Bus activation: pointeurd, the prefs app
  udev/70-pointeur.rules           read access to the supported presenters only
  icons/, man/
po/                        translations: pointeur.pot, LINGUAS, <lang>.po, README.md
packaging/rpm/             pointeur.spec (Fedora guidelines), build.sh, rpmlintrc
packaging/deb/build.sh     builds the .deb in a container
debian/                    Debian source packaging (3.0 quilt, orig-vendor component)
tools/
  dist.sh                  source tarballs (git archive + cargo vendor) into target/dist/
  release.sh               bump, date, tag a release
  update-po.sh             extract strings, update and check translations
  dev-install.sh           per-user development install (~/.local), no packaging, no sudo
  dev-uninstall.sh
website/                   the project page (GitHub Pages, pointeur.sevenportals.net)
.github/workflows/         CI: tests, packages, release assets, the website
```

The names are fixed. Changing any of them needs a migration plan for installed
systems.

| What | Name |
|---|---|
| App ID, GSettings schema, D-Bus name of pointeurd | `net.sevenportals.Pointeur` |
| Settings path | `/net/sevenportals/Pointeur/` |
| D-Bus object / interface | `/net/sevenportals/Pointeur`, `net.sevenportals.Pointeur1` |
| Preferences app ID (its own D-Bus name, desktop file) | `net.sevenportals.Pointeur.Preferences` |
| Extension UUID / its D-Bus name | `pointeur@sevenportals.net`, `net.sevenportals.Pointeur.Shell` |
| Packages, binaries, unit, text domain | `pointeur`, `pointeurd`, `pointeur-prefs`, `pointeurd.service`, `pointeur` |

The preferences app has its own ID because a GTK app owns its ID as a D-Bus name, and
`net.sevenportals.Pointeur` belongs to pointeurd. Notifications point at the
preferences' desktop file.

## 3. Build, install and packages

**One version.** The version lives in `[workspace.package] version` in
`Cargo.toml`, and everything else follows from it:

- The binaries get it through `POINTEUR_VERSION`, which becomes
  `pointeur_dbus::VERSION`. It is shown in About and logged by pointeurd.
- The extension gets it as `metadata.json`'s `version-name`, set at install.
- `tools/release.sh` copies it to the spec's `Version` and to the AppStream release
  entry.

Between releases, the packages carry a snapshot version that sorts before the next
release. `tools/dist.sh` prints it:

| Package | Snapshot version |
|---|---|
| RPM | `1.0.0-0.<commits>.git<hash>` |
| deb | `1.0.0~0.<commits>.git<hash>-1~<distro>` |

**One install path.** `Makefile` builds and knows where every file goes. All builds
use it:

- **From source:** `make && sudo make install PREFIX=/usr/local && sudo make
  post-install`.
- **RPM:** `%cargo_build` (Fedora's Rust flags), then `make data` and
  `%make_install`.
- **deb:** `debian/rules` calls `make build`, `make check` and `make install`.

Give `make` and `make install` the same `PREFIX`, because the translations' path is
compiled in (`POINTEUR_LOCALEDIR`). The user unit and D-Bus service files are
templates. Install fills in `@BINDIR@`, so a `/usr/local` install points at
`/usr/local/bin`.

**Packages** build offline, from two tarballs that `tools/dist.sh` makes from HEAD.
Both are attached to every GitHub release. The release names the .deb files with `.` in place of `~` (`pointeur_1.0.0-1.ubuntu26.04_amd64.deb`), because GitHub would anyway; the README uses those names.

- `Pointeur-<v>.tar.gz` is a `git archive` of the tree, identical in layout to
  GitHub's tag archive.
- `Pointeur-<v>-vendor.tar.xz` holds the crates from `Cargo.lock` (`cargo vendor`).

| | RPM | deb |
|---|---|---|
| Build script | `packaging/rpm/build.sh [fedora-release]` | `packaging/deb/build.sh [ubuntu:26.04\|debian:testing]` |
| Container | `registry.fedoraproject.org/fedora:N` | `docker.io/library/<image>` |
| Crates | Source1, `%cargo_prep -v vendor` | component tarball `orig-vendor` → `vendor/` |
| Bundled crates declared | `bundled(crate(…))` (automatic), `LICENSE.dependencies`, `cargo-vendor.txt` | `debian/copyright` (`vendor/*`) |
| Checks | `%check`: cargo tests, `make check-data`, desktop and AppStream validation; rpmlint | `make check`; lintian |
| Output | `target/packages/fedora-N/` | `target/packages/<distro>/` |

The rules that keep the packages compliant:

- **pointeurd is not enabled by a systemd preset.** Fedora and Debian don't let
  packages enable services. The autostart entry starts it instead.
  `dh_installsystemduser --no-enable` keeps Debian's helper from enabling it.
- **No custom scriptlets beyond udev.** Schemas, icons and desktop databases are
  handled by the distributions' file triggers. `%post` and `postinst` only re-trigger
  udev, so an already-connected presenter becomes readable without being re-plugged.
- **The Debian clean step keeps `Cargo.toml.orig`.** `dh_clean` deletes `*.orig`
  files, but cargo checksums the vendored crates' `Cargo.toml.orig`, so
  `debian/rules` runs `dh_clean -XCargo.toml.orig`.

**Targets.** GNOME Shell 50 and 51 (`extension/metadata.json` `shell-version`),
libadwaita 1.7 or later, GTK 4.10 or later, Rust 1.88 or later. The current
builds are:

- Fedora 45 (GNOME 51);
- Ubuntu 26.04 LTS (GNOME 50, Rust 1.93);
- Debian testing (GNOME 51).

Supporting a new GNOME version means adding it to `shell-version` and running the
headless tests on that shell ([§13](#13-testing)).

**Releases** (`tools/release.sh 1.2.3`). The script:

1. Sets the version in `Cargo.toml`, `Cargo.lock`, the spec and `metadata.json`.
2. Turns CHANGELOG.md's `[Unreleased]` into the release and dates it.
3. Dates the metainfo's `<release>` entry, which must already exist. Write its notes
   with the changelog.
4. Adds the spec and `debian/changelog` entries.
5. Commits and tags `v1.2.3`.

It never pushes. Pushing the tag runs `.github/workflows/release.yml`, which builds
both packages and attaches them, with the tarballs, to the GitHub release.

## 4. pointeurd

A tokio program with one main loop (`main.rs`). Everything arrives in it as a
message: presenter events, HID++ events, settings changes, D-Bus requests, tray
commands and timer ticks. It updates the state and publishes it. Modules:

| Module | Role |
|---|---|
| `main.rs` | The loop and the glue: spot state, modes, motion, timer, HID++ sessions per presenter, battery notices. |
| `service.rs` | The D-Bus object. It holds published state and forwards requests to the loop (`Request`); it has no logic of its own. |
| `settings.rs` | Watches the keys pointeurd acts on, from a thread running a GLib main loop (GSettings notifications need one; the rest is tokio). Writes only `mode`. |
| `modes.rs` | Pure: the cycle of pointing modes, the next one on a double-click, and keeping `mode` on a mode that is on. |
| `timer.rs` | Pure: the presentation timer. States are off, armed, running and overtime. Reminders fall due at their times, and the end signal at the end; nothing happens after the end. A vibration due while the presenter sleeps is played when it wakes, up to 5 minutes late. |
| `tray.rs` | The StatusNotifierItem (`ksni`) shown by the AppIndicator extension. Its menu: presenter and battery, the modes that are on, Show Now, timer, Preferences, Quit. |
| `notify.rs` | Desktop notifications, also logged, one setup notice at a time. |
| `desktop.rs`, `gnome.rs` | The desktop backend. On GNOME it keeps the extension enabled and tells the user what stops the pointer from showing. It also reports whether the extension can move the cursor (API 3). |

**Keeping the extension working** (`gnome.rs`) is a pure decision function, with
unit tests.

1. Wait 5 seconds after start, because GNOME loads extensions after login. Then
   reassess on every `ExtensionStateChanged` for the UUID, and on every owner change
   of `org.gnome.Shell` or `net.sevenportals.Pointeur.Shell`.
2. If extensions are disabled globally, notify the user.
3. If the extension is unknown to the shell (installed during this session), notify
   "log out and back in once".
4. If the extension is not running, the user's `enabled` flag decides:
   - enabled: stay quiet (the shell is paused or starting);
   - never enabled on this account: call `EnableExtension` (first run);
   - disabled after having been enabled: that is the user's choice, so notify once.

   The marker for "seen enabled" is `$XDG_STATE_HOME/pointeur/extension-enabled-once`.
5. On an error or an out-of-date extension, notify the user.
6. If the extension speaks another API version (after an update), notify "log out
   and back in to finish the update". The extension hides itself in that case.

**Motion** (the `pointer-motion` setting). When it is `pointeur` and the extension
speaks API 3, pointeurd turns on raw motion for the long press:

1. The Spotlight stops moving the cursor while it points.
2. pointeurd scales each HID++ motion report by `MOTION_GAIN` (1.0) times the current
   mode's `<mode>-speed`, with no acceleration curve.
3. It sends the result as the `Motion(dd)` signal.
4. The extension warps the cursor by that amount.

In every other case the presenter moves the cursor natively, through GNOME's curve:
the setting is `native`, the extension is away (lock screen), or the pointer was
switched on by hand (a mouse). pointeurd never writes GNOME's mouse settings or the
presenter's firmware speed.

## 5. pointeur-device

| Module | Role |
|---|---|
| `models.rs` | The supported presenters: the Spotlight's USB receiver `046d:c53e` and Bluetooth `046d:b503`. Every entry must also be in `data/udev/70-pointeur.rules`. |
| `monitor.rs` | Discovery and reading, described below. |
| `spot.rs` | The spot state machine. It is pure, with explicit timestamps, and tested. |
| `keys.rs` | Next and Back read from the presenter's raw keyboard reports on hidraw. Read-only, so a key remapper that grabs the input node (keyd) doesn't hide them from Pointeur. |
| `hidpp/` | HID++, described below. |

**`monitor.rs`** finds and reads the presenters:

- It scans `/dev/input`, then watches it with inotify. Each node is identified from
  sysfs, and only matching nodes are opened.
- Nodes are opened read-only and never grabbed, so the presenter's keys keep reaching
  the slideshow.
- A hotplugged node can be unreadable for a moment, because udev grants access just
  after the node appears. Such a node is retried on `IN_ATTRIB`, and only reported
  unreadable after 2 seconds.

**`spot.rs`** decides when the pointer shows:

- On HID++ presenters it shows from long-press press to release, so it stays up while
  the remote is held still.
- If no motion arrives for 30 seconds while held, the press counts as lost and the
  pointer goes.
- On presenters without HID++, motion shows it and 600 ms without motion hides it.
  Motion within 250 ms of a slide key doesn't count, because some models leak motion
  on Next or Back. These rules come from Projecteur.
- A pointer switched on by hand stays until switched off, or until the presenter
  takes over.

**`hidpp/`** handles HID++ for presenters that support it:

- `connection.rs`: one reader thread per hidraw node, with async request and answer
  matching.
- `message.rs`: message framing.
- `spotlight.rs`: the features and their calls.
- `mod.rs`: one session per presenter. It reads details and battery, diverts the
  double-click and the long press, verifies and re-applies the diversion, plays
  vibrations, and reports `Ready`, `Battery`, `SwitchHighlight`, `Hold`, `Motion`
  and `Unreachable`.
- Software ID `0x0E`.

## 6. D-Bus interface

pointeurd owns `net.sevenportals.Pointeur` on the session bus. Its object is
`/net/sevenportals/Pointeur` and its interface `net.sevenportals.Pointeur1`. The
names and the client proxy are in `crates/pointeur-dbus`. The extension declares the
part it uses in `extension.js`.

| Member | Kind | Meaning |
|---|---|---|
| `ApiVersion` | property `u` | Currently 3. Bump it on any incompatible change in behavior, in both `pointeur-dbus` and `extension.js`. |
| `Version` | property `s` | pointeurd's version. |
| `SpotState` | property `s` | `off`, `pointing` (the presenter points; ends on its own) or `manual` (switched on by hand). One property on purpose: two flags announced one after the other were briefly inconsistent (API 2). |
| `Devices` | property `a(sqq)` | Connected presenters: name, vendor ID, product ID. During a USB/Bluetooth handover the same presenter can appear twice for a few seconds. |
| `Details` | property `a{sv}` | The first presenter's details. Keys: `model`, `connection`, `device-name`, `firmware` (`as`), `unit-id`, `model-id`, `battery-level` (`u`), `battery-status`. A key is absent when unknown. `unit-id` identifies the user's device: show it in the Device Details dialog, never in shared text such as the debug info. |
| `TimerState`, `TimerStarted` | properties `s`, `t` | `off`, `armed`, `running` or `overtime`; the start time in µs since the epoch (0 when not running). |
| `SetSpotActive(b)`, `ToggleSpot()` | methods | Switch the pointer on or off by hand. |
| `StartTimer()`, `StopTimer()` | methods | Arm or disarm the timer. |
| `TestVibration(s)` | method | Play a pattern: `1`, `2`, `3`, `long` or `end`. |
| `Press(s)` | signal | A button: `top` (click), `next`, `back`. Needed by region selection. |
| `PresenterLost()` | signal | The presenter was unplugged, changed connection, or fell asleep. |
| `Motion(dd)` | signal | Cursor movement in logical pixels while the presenter points (§4). |

The extension owns `net.sevenportals.Pointeur.Shell`. Its object is
`/net/sevenportals/Pointeur/Shell` and its interface
`net.sevenportals.Pointeur.Shell1`. It has two properties:

- `ApiVersion`: pointeurd compares it with its own;
- `DebugStatus`: the pointer's state as JSON, for tests.

## 7. Settings

All settings are in `data/net.sevenportals.Pointeur.gschema.xml`, which documents
each key. The groups:

- **Modes:** `modes` `a(sb)` is every mode, in cycle order, with on or off. `mode`
  is the current one. pointeurd writes `mode` on a double-click, and the prefs write
  it when a mode is picked. The prefs never let the last mode be switched off.
- **Per-mode looks**, named `<mode>-<setting>`:
  - `spotlight-*` and `magnifier-*`: size, dimming, dimming color, border;
    `magnifier-factor` and `magnifier-sharpen`;
  - `laser-size`, `laser-color`, `laser-glow`;
  - `squarelight-selection` (fixed or drag), `-size`, `-aspect`, dimming, border.
- **Links:**
  - `dimming-linked`: changing dimming in one mode sets it in every mode that dims;
  - `speed-linked`: the same for `<mode>-speed`.

  The prefs do the copying (`pointer.rs`, `Link`). The extension and pointeurd only
  read the per-mode keys.
- **Behavior:** `pointer-motion` (`pointeur` or `native`), `<mode>-speed`,
  `hide-cursor`, `cancel-spot-shortcut` (Esc).
- **Timer:** `timer-duration`, `timer-reminders` `a(us)` (minute and pattern),
  `timer-end-signal`, `timer-trigger`, `timer-strength`.

Rules:

- Only pointeurd's `settings.rs` and the prefs write settings, and pointeurd writes
  only `mode`.
- No component writes another program's settings: not GNOME's, not the presenter's
  firmware.
- A new key needs a default that works on a projector, a summary and a description.

## 8. GNOME Shell extension

The extension is plain GJS with no build step and no I/O. Everything created in
`enable()` is destroyed in `disable()`.

| File | Role |
|---|---|
| `extension.js` | D-Bus (the pointeurd proxy, its own `…Shell` name) and the cancel key (Esc) binding. Nothing else. |
| `pointing.js` | **The logic, as plain data, with no GNOME imports.** `reduce(state, event, now)` returns the next state, plus requests to pointeurd. `view(state, monitors)` returns everything that should be on screen: shade, magnifier, laser, crosshair, cursor hidden, windows keep the pointer, unredirect, mouse grab, activity watch, Esc bound. Tested with `gjs` alone. |
| `pointer.js` | Turns pointeurd's state and signals, the mouse, keys, settings and monitor changes into events. Its single `_render()` makes the screen match the view, changing only what differs. `moveBy()` applies `Motion`, carrying sub-pixel remainders and keeping the cursor on the monitors. |
| `shader.js` | Fragment-shader effects on both GNOME versions: `Clutter.ShaderEffect` with a static `Cogl.Snippet` on GNOME 51, `Shell.GLSLEffect` on GNOME 50 (each version's own `ui/lightbox.js` pattern). Uniforms are set with `setUniform(name, count, values)`. |
| `shade.js` | The dimmed screen with a hole: a disc or a rectangle (signed distance), with an optional border. A shader effect from `shader.js`. One actor per monitor. |
| `magnifier.js` | A `Clutter.Clone` of `global.window_group`, scaled around the cursor, clipped to the lens (`clip_to_allocation`, needed under fractional scaling) and masked by a shader. It sits under the shade. |
| `laser.js` | The dot: a bright core with a colored glow. |
| `crosshair.js` | The cursor theme's `crosshair`, read from its Xcursor file at the cursor size, or a white cross as a fallback. It is drawn by Pointeur, because the system cursor is never changed (see below). |

**Rules learned the hard way.** Don't undo these without re-testing the cases they
fix.

- **Draw above everything.** Overlays use `Main.layoutManager.addTopChrome()` with
  `reactive: false`. While shown, they call
  `global.compositor.disable_unredirect()`, or fullscreen slideshows and video bypass
  the compositor.
- **Hiding the cursor also unfocuses the windows.** `inhibit_cursor_visibility()`
  takes the pointer from them: no clicks, scrolling or hover reach apps.
  - That is wanted while the presenter points: no stray clicks, and slideshow
    toolbars don't pop up.
  - For a pointer switched on by hand (a mouse), `pointer.js` also calls
    `seat.inhibit_unfocus()`, as GNOME's magnifier does, so clicks go through.
  - The order matters. Keep focus *before* hiding the cursor, and release it only
    *after* showing it again.
  - Both calls are reference-counted and must stay balanced. That is why only
    `_render()` changes them.
- **Never change the system cursor shape.** `set_cursor_type()` left the crosshair
  stuck after a region selection, even after a pointer warp. Draw the crosshair
  instead, over the hidden cursor.
- **Region selection with the mouse** grabs the whole stage (`Main.pushModal` on a
  full-stage actor), like GNOME's screenshot area selection, so the app below sees no
  press or drag.
- **Knowing that the user did something else** uses Mutter's idle monitor. Only the
  idle monitor sees pointer input going to Wayland clients; the stage's
  `captured-event` doesn't. It allows 200 ms (`ACTIVITY_GRACE`) and 150 ms of grace
  around a hold for the presenter's own motion.
- **Moving the cursor** uses `seat.warp_pointer()`, at about 19 µs per call and
  about 100 calls per second.
- **Top-bar menus open above the shade.** They raise themselves when they open
  (`ui/popupMenu.js`). This is accepted.

**Region selection** (Squarelight, drag to select) has two flows.

- **With the presenter:**
  1. The first hold is *aiming*: a crosshair follows the pointer.
  2. Releasing *anchors* the first corner.
  3. The second hold is *drawing*.
  4. Releasing *selects* the region. A region under 24 px returns to *anchored*.

  The region stays until any of these: a top click, Next or Back, any other input,
  Esc, the presenter lost, a mode or monitor change, or pointeurd going away.
- **With a mouse** (switched on by hand): press, drag and release under a grab. The
  region then stays while the mouse is used normally, until Esc or until it is
  switched off.

## 9. Preferences app

GTK 4 and libadwaita. Rows are bound straight to GSettings (`gio::Settings::bind`),
so the app has no save button and no state of its own.

| File | Role |
|---|---|
| `main.rs` | Startup, actions, About: release notes from the metainfo text, Thanks To first, and debug info that names the presenter's model but never its unit ID. |
| `window.rs` | The window: tabs in the header (bottom bar when narrow), 600 px wide so translations fit. |
| `pointer.rs` | Pointer tab: a mode selector, then the selected mode's look, motion, and Test on Screen. Picking a mode that is on makes it current. When the current mode changes elsewhere, the tabs stay and a toast says so. Also holds the dimming and speed links (`Link`). |
| `timer.rs` | Timer tab: live status (clock, timeline, Arm / Cancel / Stop), duration and end signal, reminders added and removed (at most 10, inside the duration), and the trigger. |
| `presenter.rs` | Presenter tab: the device (battery, Device Details), the mode sequence (on/off, up/down), Hide Cursor, Direct Pointer Motion. |
| `daemon.rs` | Follows pointeurd: whether it runs, the presenter, details, and the timer state. Also makes calls into it. |
| `modes.rs` | The `modes` list as the prefs see it. |
| `stepper.rs` | Number rows: a − and + stepper for small values, a slider for percentages. |

Wording follows the GNOME HIG, in US English and title case for titles. Strings
for translation must not be written inside `glib::clone!` ([§10](#10-translations)).

## 10. Translations

One gettext text domain, `pointeur`, serves every part:

- the prefs and pointeurd, through `gettext-rs` with the system's gettext
  (`pointeur_dbus::i18n`: `init()`, `fill()` for `{named}` placeholders, `n_()` for
  tables);
- the extension, through `gettext-domain` in `metadata.json`;
- the launcher, through `msgfmt --desktop`;
- the AppStream metadata, through `msgfmt --xml`.

`tools/update-po.sh` extracts the strings with xgettext 1.0, which supports Rust,
into `po/pointeur.pot`, and merges them into the `.po` files. `--check` validates
the catalogs and fails if a marked string is missing from the template:

- xgettext doesn't look inside macro calls, so a string inside `glib::clone!` is
  silently left out;
- put translator comments on the line directly above the `gettext` call.

Languages are listed in `po/LINGUAS`: Russian and French. The glossary is in
`po/README.md`.

## 11. GNOME facts Pointeur relies on

Verified on GNOME Shell 51 (Fedora 45):

- An extension in `/usr/share/gnome-shell/extensions` when the shell starts can be
  enabled over D-Bus (`EnableExtension`) at once.
  - One installed *after* the shell started stays unknown until the next login.
  - A failed enable isn't remembered, so pointeurd re-checks at every start.
- `disable-user-extensions` disables system extensions too.
- Extensions are disabled while the screen is locked. pointeurd then falls back to
  native motion.
- `Shell.GLSLEffect` is gone in GNOME 51, and `Clutter.ShaderEffect` has no
  `get_static_snippet` in GNOME 50. Write shaders through `extension/shader.js`,
  which picks the right one.
- `Main.pushModal` has no `get_seat_state`, and `seat.get_pointer()` doesn't exist.
- GNOME blends in linear light, so 60 % dimming darkens a light area to about 73 %.
- GNOME's pointer acceleration (adaptive) is global, with no per-device setting.
  That is why Pointeur moves the cursor itself ([§4](#4-pointeurd)).

## 12. The Logitech Spotlight and HID++

The Spotlight connects two ways:

| | USB receiver | Bluetooth |
|---|---|---|
| IDs | `046d:c53e` | `046d:b503` |
| Input devices | keyboard, mouse, consumer control, system control | "SPOTLIGHT Keyboard" and "SPOTLIGHT Mouse", grouped by Bluetooth address |

- The receiver pairs with one device at most, so the udev rule can't expose anything
  else.
- Unplugging the receiver makes the Spotlight reconnect over Bluetooth by itself.
  Re-plugging it drops the Bluetooth link about 2.5 seconds later. So two presenters
  can be connected at once.
- Over the receiver, the mouse device reports motion about every 8 ms while
  pointing.
- Held still, it sends little or no motion: a trickle with gaps of about 500 ms over
  the receiver, and silence over Bluetooth.

HID++ 2.0 features used:

| Feature | Use |
|---|---|
| `0x1B04` reprogrammable controls v3 | Divert `0x00DF` "Switch Highlight": the firmware turns a double-click into this control. Undiverted, it reaches the slideshow as two clicks. Divert `0x00D8` "Cursor Button Long Press": press and release notifications. With raw XY (setCidReporting flags `0x33`), native motion stops and motion arrives as function-1 notifications: signed 16-bit dx/dy, about 100 per second, clipped at ±127. |
| `0x1000` battery | Level, next level, charging; pushed updates. |
| `0x0003` / `0x0005` | Firmware, serial (the unit ID), model name. |
| `0x1D4B` and receiver connection messages | Reconnect and wake: re-apply the diversion. |
| `0x1A00` presenter control | Vibration: function 1, `[length, 0xE8, intensity]`. A pulse is length 0 (about 0.4 s), with pulses 0.8 s apart; long is length 3. Never send during a buzz. |

- **Diversion is not persistent.** Pointeur re-applies it on every connect and wake.
  Solaar re-applies its own saved settings about 2 seconds after a reconnect, so
  Pointeur re-checks 8 times over 6 seconds.
- **Left alone on purpose:**
  - `0x0020` reset: Projecteur sends it on connect, and it wipes other programs'
    settings;
  - firmware update;
  - the device-config features;
  - `0x2205` pointer speed: every step is usable but none removes GNOME's
    stickiness, so it isn't worth a setting.
- **Spotlight 2** uses `0x19B0` haptics for vibration, which is untested.
- **Key remappers** (keyd, kmonad, input-remapper) may grab the keyboard node.
  Pointeur reads Next and Back from hidraw, and motion and the top button from HID++
  or the mouse node, so they don't get in the way.

## 13. Testing

**`make check`** runs everything that needs no hardware:

- the Rust unit tests: spot logic, modes, timer, the GNOME decision function, HID++
  framing;
- the pointing logic (`gjs`);
- translations (`update-po.sh --check`);
- desktop-file and AppStream validation.

Both package builds run it.

**A headless GNOME Shell**, for the extension and the prefs: a fake pointeurd on a
private bus, screenshots of the prefs. **Isolate it fully.**

- Set `HOME`, every `XDG_*` directory and `GSETTINGS_BACKEND=memory` *before*
  `dbus-run-session`. Otherwise the D-Bus-activated dconf service, or the installed
  pointeurd, starts with the real environment.
- Run every script with a bus configuration that has only the test's service
  directory. A plain `dbus-run-session` can D-Bus-activate the real
  `/usr/bin/pointeurd`. That copy talks to the real presenter, and its exit resets
  the user's button diversions.
- Never kill or replace the user's running pointeurd or windows.
- The test extension directory must be named `pointeur@sevenportals.net`. Otherwise
  the installed system extension loads instead.
- Run `gnome-shell --headless --virtual-monitor 1100x900` with the extension enabled
  in the test's dconf.
- A fake daemon implements `net.sevenportals.Pointeur1` with `Fake…` methods that
  inject presses, motion and loss.
- Drive the test with `gdbus` and a little input injection, and read the extension's
  `DebugStatus`.

**Another GNOME version** (GNOME 50: Ubuntu 26.04) runs the same way inside a
container. Install `gnome-shell`, start a system bus with a stand-in for logind
(GNOME Shell won't start without one), and pass `/dev/dri` for a real renderer. The
container is isolated from the desktop by construction.

**On the device**, before a release: a real presentation, over the receiver and over
Bluetooth.

1. Hold to point, in every mode.
2. Double-click to cycle.
3. Region selection, with the remote and with the mouse.
4. Run the timer to the end.
5. Unplug while pointing.
6. Lock and unlock while pointing.
7. A slideshow in LibreOffice and in a browser, fullscreen, at fractional scaling.

## 14. How to…

**Add a pointing mode:**

1. Add it to the default of `modes` in the schema, with its `<mode>-*` keys and
   `<mode>-speed`.
2. In `pointing.js`, give `view()` the mode's layers, and extend the tests.
3. Draw it in a new renderer in `pointer.js`, following the stacking.
4. Give it a label and a look group in `crates/pointeur-prefs/src/modes.rs` and
   `pointer.rs`.
5. Add it to the mode lists in `pointeurd` (`modes.rs`) and the tray.
6. Run `update-po.sh` and translate the new strings.

**Add a setting:**

1. Add the key to the schema.
2. Bind it in the prefs.
3. Read it where it acts: the extension reads its own keys; pointeurd reads only
   behavior keys, through `settings.rs` `Change`.
4. Mention it in [§7](#7-settings) if it is a new kind.

**Support another presenter:**

1. Add its IDs to `models.rs` *and* `data/udev/70-pointeur.rules`. Each line names
   exact IDs, and nothing may match another device.
2. Add the modalias to the metainfo.
3. Check which input nodes it has, whether it leaks motion after slide keys, and
   whether it speaks HID++ (`cargo run -p pointeur-device --example hidpp`).

Generic USB chips can be shared with keyboards or webcams, so add only IDs that were
checked.

**Change the D-Bus API:**

1. Change `crates/pointeur-dbus`, `service.rs`, `extension.js` and this document's
   [§6](#6-d-bus-interface).
2. If old peers would misbehave, bump `API_VERSION` in `pointeur-dbus` and
   `extension.js`. pointeurd then tells users with the old extension still loaded to
   log out once.

**Add a language:** see `po/README.md`.

**Make a release:**

1. Write CHANGELOG.md's `[Unreleased]` section and the metainfo `<release>`.
2. Run `tools/release.sh X.Y.Z`.
3. Push the commit and the tag.

## 15. Decisions and rejected alternatives

| Topic | Decision | Not chosen, and why |
|---|---|---|
| Language | Rust for the daemon and prefs; GJS for the extension (the shell requires it). | TypeScript for the extension: a build step for a small extension. |
| Who draws | A GNOME Shell extension. | A layer-shell or fullscreen client window: it can't stay above fullscreen windows on Wayland, and screen shares may skip it. |
| Magnifier | A `Clutter.Clone` inside the extension. | GNOME's own magnifier (global, changes user settings); screenshot zoom (not live). |
| Pointer speed | Pointeur moves the cursor while the presenter points (§4). | Switching GNOME's acceleration while pointing (Mutter may lag, and it rewrites the user's settings); the presenter's firmware speed (`0x2205`: doesn't remove the stickiness). |
| When the pointer shows | The long press diverted over HID++ (exact). | Motion only: it flickers when the remote is held still. |
| Device access | Its own udev rule, `uaccess`, exact IDs, read-only. | Relying on `solaar-udev`; Projecteur's rules (a Bluetooth line *sets* `LIBINPUT_DEVICE_GROUP`, so it matched every input device). |
| Key remapping (uinput) | Not done. | It would let user programs inject input; the diverted controls cover what's needed. |
| Starting pointeurd | XDG autostart, starting the user unit. | A systemd preset (not allowed by Fedora or Debian policy). |
| Tray | StatusNotifierItem (`ksni`). | A shell panel indicator: everything the tray does is also in the prefs, and it would tie more UI to the shell's API. |
| Desktop | GNOME only, behind a `desktop.rs` backend. | KDE Plasma: possible later through another backend; the extension's job would need a KWin script or effect. |
| Mode cards with previews | Dropped. | Tried in the wireframes: the tabs and Test on Screen show the look better. |
