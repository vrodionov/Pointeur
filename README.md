# Pointeur

**Spotlight, magnifier and laser for presentation remotes, on GNOME.**

Hold the top button of your remote, and the screen dims around a spotlight that
follows your hand. Let go, and it's gone. Double-click to switch to another way of
pointing.

Pointeur is drawn by GNOME Shell itself, so it shows over full-screen slides, in
screen shares and in recordings. A presentation timer vibrates the remote at the
times you choose.

![The spotlight over a slide](website/screenshots/spotlight.png)

| Spotlight | Magnifier | Laser | Squarelight |
|---|---|---|---|
| ![](website/screenshots/spotlight.png) | ![](website/screenshots/magnifier.png) | ![](website/screenshots/laser.png) | ![](website/screenshots/squarelight.png) |
| A bright circle; the rest dims | A live, sharpened lens | A red or green dot with a glow | A bright rectangle, or a region you draw |

Website: <https://pointeur.sevenportals.net>

## Requirements

- **GNOME 50 or 51 on Wayland.** Tested on Fedora 45, Ubuntu 26.04 LTS and Debian
  testing.
- **A Logitech Spotlight**, over its USB receiver or Bluetooth. Other remotes aren't
  supported yet ([contributing](#contributing)).
- **Optional:** GNOME's AppIndicator extension, for the tray icon. Ubuntu has it
  built in; on Fedora it is installed with Pointeur and turned on in the Extensions
  app. Everything in the tray menu is also in the preferences.

## Install

### From a package

Download the package for your system from the
[latest release](https://github.com/vrodionov/Pointeur/releases/latest), then
install it:

| System | Command |
|---|---|
| Fedora 45 | `sudo dnf install ./pointeur-1.0.0-1.fc45.x86_64.rpm` |
| Ubuntu 26.04 LTS | `sudo apt install ./pointeur_1.0.0-1~ubuntu26.04_amd64.deb` |
| Debian testing | `sudo apt install ./pointeur_1.0.0-1~debian_amd64.deb` |

**Then log out and back in once.** GNOME loads Pointeur's Shell extension at login,
and Pointeur turns it on by itself the first time.

### From source

You need Rust 1.88 or later, GTK 4.10 and libadwaita 1.7 development files, and
gettext.

| System | Command |
|---|---|
| Fedora | `sudo dnf install cargo rust gtk4-devel libadwaita-devel gettext make` |
| Ubuntu, Debian | `sudo apt install cargo rustc libgtk-4-dev libadwaita-1-dev gettext make pkgconf` |

Then build and install:

```sh
git clone https://github.com/vrodionov/Pointeur.git && cd Pointeur
make                                # builds for /usr/local
sudo make install
sudo make post-install              # settings schema, icons, udev rules
```

Log out and back in once. To remove it, run `sudo make uninstall`.

To build into another prefix, pass the same `PREFIX` to `make` and to
`make install`, for example `PREFIX=/usr`.

### Building the packages yourself

`packaging/rpm/build.sh` and `packaging/deb/build.sh` build the packages in a podman
container from the committed tree, run their checks, and put the result in
`target/packages/`. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#3-build-install-and-packages).

## Use

| Do this | Get this |
|---|---|
| Hold the top button | The pointer shows while you hold it and follows the remote. |
| Double-click the top button | Switch to the next pointing mode. |
| Next, Back | Change slides as always. |
| Esc | Turn off a pointer you switched on by hand. |

**The preferences** are listed in your apps as *Pointeur*, and also open from the
tray. They have three tabs:

- **Pointer:** each mode's look, its pointer speed, and Test on Screen.
- **Timer:** the presentation's length, vibration reminders, and the end signal. Arm
  the timer, and it starts at your first press.
- **Presenter:** battery, which modes the double-click cycles through and in what
  order, and pointing behavior.

**Squarelight** can draw a region:

1. Set its *Selection* to *Drag to Select*.
2. Hold the top button to aim, and release to anchor the first corner.
3. Hold again to draw, and release to keep the region.
4. Any key, click or Esc clears it.

With a mouse, choose *Select Region* in the tray and drag.

**A pointer without a remote:** *Show … Now* in the tray switches the pointer on, for
a video call for example. Clicks still reach your apps. Esc turns it off.

| | |
|---|---|
| ![Pointer tab](website/screenshots/pointer.png) | ![Timer tab](website/screenshots/timer.png) |

## Troubleshooting

- **Nothing happens when I hold the button.** Log out and back in once after
  installing. If Pointeur still can't show the pointer, it says why in a
  notification: for example, the extension is turned off in the Extensions app, or
  extensions are off altogether.
- **No tray icon:** turn on the *AppIndicator and KStatusNotifierItem Support*
  extension.
- **The remote isn't found:** unplug the USB receiver and plug it back in, or switch
  the remote off and on. Pointeur reads only the supported remotes, through its udev
  rule (`70-pointeur.rules`).
- **Solaar or keyd** can run alongside Pointeur.
- **Logs:** `journalctl --user -u pointeurd`. For more detail, run
  `systemctl --user edit pointeurd` and set
  `Environment=RUST_LOG=pointeurd=debug,pointeur_device=debug`.
- **Reporting a problem:** in the preferences, open *About Pointeur* →
  *Troubleshooting* → *Debugging Information*, and paste it into a
  [new issue](https://github.com/vrodionov/Pointeur/issues). It lists versions and
  your remote's model, never its serial number.

## Contributing

Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) first. It describes how the daemon,
the GNOME Shell extension and the preferences fit together. It also has step-by-step
guides for common changes: a new pointing mode, a new setting, another remote, a new
language.

- `make check` runs the tests.
- `tools/dev-install.sh` installs into your home directory for development.
- Translations live in [po/](po/README.md).

Support for more remotes is welcome. It needs someone who owns the device to check
its IDs and behavior.

## License

Apache License 2.0; see [LICENSE](LICENSE).

Pointeur is its own program, written in Rust for GNOME. Some of its knowledge of
presentation remotes comes from the reverse engineering in
[Projecteur](https://github.com/jahnf/Projecteur) (MIT license), which also inspired
it. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

Logitech and Spotlight are trademarks of Logitech. Pointeur is not affiliated with
Logitech.
