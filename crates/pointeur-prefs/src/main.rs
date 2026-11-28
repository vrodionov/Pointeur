//! `pointeur-prefs`: Pointeur's preferences window (GTK 4 + libadwaita).
//!
//! Settings are bound straight to GSettings (`net.sevenportals.Pointeur`), so there
//! is no save button and no state of its own; pointeurd and the GNOME Shell extension
//! pick up changes immediately. See docs/ARCHITECTURE.md §9.

// SPDX-License-Identifier: Apache-2.0

mod daemon;
mod modes;
mod pointer;
mod presenter;
mod stepper;
mod timer;
mod window;

use adw::prelude::*;
use adw::{gio, glib};
use pointeur_dbus::i18n::gettext;

/// Not `net.sevenportals.Pointeur`: a GTK app owns its ID as a D-Bus name, and that
/// one belongs to pointeurd.
pub const APP_ID: &str = "net.sevenportals.Pointeur.Preferences";
pub const SCHEMA_ID: &str = "net.sevenportals.Pointeur";
pub const ICON_NAME: &str = "net.sevenportals.Pointeur";

fn main() -> glib::ExitCode {
    // Before any text is created: the language follows the session.
    pointeur_dbus::i18n::init();
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_startup(setup_actions);
    app.connect_activate(|app| {
        // A second launch (tray, app grid) just brings the existing window forward.
        if let Some(window) = app.active_window() {
            window.present();
            return;
        }
        window::build(app).present();
    });
    app.run()
}

fn setup_actions(app: &adw::Application) {
    let about = gio::ActionEntry::builder("about")
        .activate(|app: &adw::Application, _, _| show_about(app))
        .build();
    let reset = gio::ActionEntry::builder("reset")
        .activate(|_: &adw::Application, _, _| {
            if let Some(settings) = window::settings() {
                window::reset_all(&settings);
            }
        })
        .build();
    let quit = gio::ActionEntry::builder("quit")
        .activate(|app: &adw::Application, _, _| app.quit())
        .build();
    app.add_action_entries([about, reset, quit]);
    app.set_accels_for_action("app.quit", &["<Control>q"]);
    app.set_accels_for_action("window.close", &["<Control>w"]);
}

const AUTHOR: &str = "Valentin Rodionov";
const WEBSITE: &str = "https://github.com/vrodionov/Pointeur";

/// The notes for this release, shown in About ("What's New"), in AppStream markup.
/// Keep in step with CHANGELOG.md.
fn release_notes() -> String {
    gettext(
        "<p>The first release, for GNOME with the Logitech Spotlight.</p><ul><li>Four pointing modes, switched with a double-click of the top button: Spotlight, Magnifier, Laser and Squarelight</li><li>The pointer shows exactly while the top button is held</li><li>Squarelight regions drawn with the presenter or the mouse</li><li>A presentation timer with vibration reminders, an end signal and overtime</li><li>Shown over full-screen slideshows, in screen shares and recordings</li></ul>",
    )
}

fn show_about(app: &adw::Application) {
    let version = pointeur_dbus::VERSION;
    // Front page: What's New, Details, Troubleshooting (with where to report an
    // issue), Credits. Kept short: no Acknowledgements entry (thanks go first in the
    // credits) and no separate Report an Issue entry.
    let about = adw::AboutDialog::builder()
        .application_name("Pointeur")
        .application_icon(ICON_NAME)
        .developer_name(AUTHOR)
        .copyright(format!("© 2026 {AUTHOR}"))
        .version(version)
        .release_notes_version(version.split('-').next().unwrap_or(version))
        .release_notes(release_notes())
        .website(WEBSITE)
        .license_type(gtk::License::Apache20)
        .comments(gettext("A pointer for presentation remotes on GNOME: spotlight, magnifier, laser and squarelight, with a presentation timer."))
        .debug_info(debug_info())
        .debug_info_filename("pointeur-debug-info.txt")
        .build();
    // Credits, thanks first. (Without a developers list, which libadwaita would put
    // above them: the author is on the front page.) Names and links aren't translated.
    let projecteur = gettext(
        "Projecteur, by Jahn Fuchs and contributors, for the inspiration and its reverse engineering of presentation remotes",
    );
    let solaar = gettext("Solaar, for documenting Logitech's HID++ protocol");
    about.add_credit_section(
        Some(&gettext("Thanks To")),
        &[
            &format!("{projecteur} https://github.com/jahnf/Projecteur"),
            &format!("{solaar} https://github.com/pwr-Solaar/Solaar"),
        ],
    );
    about.add_credit_section(
        Some(&gettext("Built With")),
        &[
            &format!("{} https://gtk.org", gettext("GTK and libadwaita")),
            "gtk-rs https://gtk-rs.org",
            "zbus https://github.com/dbus2/zbus",
            "Tokio https://tokio.rs",
            "ksni https://github.com/iovxw/ksni",
            "evdev https://github.com/emberian/evdev",
            "GNOME Shell https://gitlab.gnome.org/GNOME/gnome-shell",
        ],
    );
    about.present(app.active_window().as_ref());
}

/// For bug reports: where to report, and the versions and presenter involved. Never the
/// presenter's unit ID (it identifies the device); the model ID is the same for every
/// presenter of a model.
fn debug_info() -> String {
    let daemon = gio::DBusProxy::for_bus_sync(
        gio::BusType::Session,
        gio::DBusProxyFlags::DO_NOT_AUTO_START | gio::DBusProxyFlags::DO_NOT_CONNECT_SIGNALS,
        None,
        pointeur_dbus::BUS_NAME,
        pointeur_dbus::OBJECT_PATH,
        pointeur_dbus::INTERFACE,
        None::<&gio::Cancellable>,
    )
    .ok()
    .filter(|p| p.name_owner().is_some());
    // pointeurd's own version (it may be older until a re-login after an update).
    let daemon_version = daemon
        .as_ref()
        .and_then(|p| p.cached_property("Version"))
        .and_then(|v| v.get::<String>())
        .unwrap_or_else(|| "not running".into());
    let details = daemon
        .as_ref()
        .and_then(|p| p.cached_property("Details"))
        .map(|v| glib::VariantDict::new(Some(&v)))
        .unwrap_or_default();
    let text = |key: &str| details.lookup::<String>(key).ok().flatten();
    let presenter = match text("model") {
        Some(model) => {
            let mut lines = vec![format!("Presenter: {model}")];
            if let Some(c) = text("connection") {
                lines.push(format!("Connection: {c}"));
            }
            if let Some(id) = text("model-id") {
                lines.push(format!("Model ID: {id}"));
            }
            if let Some(fw) = details.lookup::<Vec<String>>("firmware").ok().flatten() {
                lines.push(format!("Firmware: {}", fw.join(", ")));
            }
            lines.join("\n")
        }
        None => "Presenter: none connected".into(),
    };
    let os = std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|l| l.strip_prefix("PRETTY_NAME="))
                .map(|v| v.trim_matches('"').to_owned())
        })
        .unwrap_or_else(|| "unknown".into());
    format!(
        "Report an issue: {WEBSITE}/issues\n\nPointeur preferences: {}\npointeurd: {daemon_version}\n{presenter}\nGTK: {}.{}.{}\nlibadwaita: {}.{}.{}\nOS: {os}\n",
        pointeur_dbus::VERSION,
        gtk::major_version(),
        gtk::minor_version(),
        gtk::micro_version(),
        adw::major_version(),
        adw::minor_version(),
        adw::micro_version(),
    )
}
