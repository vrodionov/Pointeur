//! The preferences window, organized by use (docs/ARCHITECTURE.md §9): Pointer (pointing
//! modes and their looks), Timer (presentation timer), Presenter (the device, the mode
//! sequence, pointing behavior).

// SPDX-License-Identifier: Apache-2.0

use adw::prelude::*;
use adw::{gdk, gio};

use crate::{SCHEMA_ID, daemon, pointer, presenter, timer};
use pointeur_dbus::i18n::{fill, gettext};

/// "Reset to Defaults": every key of the schema.
pub fn reset_all(settings: &gio::Settings) {
    if let Some(schema) = settings.settings_schema() {
        for key in schema.list_keys() {
            settings.reset(&key);
        }
    }
}

/// The settings, or `None` if the schema isn't installed.
pub fn settings() -> Option<gio::Settings> {
    let source = gio::SettingsSchemaSource::default()?;
    source.lookup(SCHEMA_ID, true)?;
    Some(gio::Settings::new(SCHEMA_ID))
}

pub fn build(app: &adw::Application) -> adw::ApplicationWindow {
    let header = adw::HeaderBar::new();
    let menu = gio::Menu::new();
    menu.append(Some(&gettext("_Reset to Defaults")), Some("app.reset"));
    menu.append(Some(&gettext("_About Pointeur")), Some("app.about"));
    header.pack_end(
        &gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .menu_model(&menu)
            .primary(true)
            .tooltip_text(gettext("Main Menu"))
            .build(),
    );

    let content: gtk::Widget = match settings() {
        Some(settings) => {
            let stack = tabs(&settings);
            // Tabs in the header; on a narrow window they move to a bar at the bottom.
            let switcher = adw::ViewSwitcher::builder()
                .stack(&stack)
                .policy(adw::ViewSwitcherPolicy::Wide)
                .build();
            header.set_title_widget(Some(&switcher));
            stack.upcast()
        }
        None => adw::StatusPage::builder()
            .icon_name("dialog-warning-symbolic")
            .title(gettext("Pointeur Isn't Installed Completely"))
            .description(fill(
                &gettext("The settings schema {schema} is missing. Reinstall Pointeur."),
                &[("schema", SCHEMA_ID)],
            ))
            .build()
            .upcast(),
    };

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    // Transient notices (e.g. "Current mode: Laser") show over the content.
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&content));
    toolbar.set_content(Some(&toasts));

    adw::ApplicationWindow::builder()
        .application(app)
        .title("Pointeur")
        .default_width(600)
        .default_height(760)
        .content(&toolbar)
        .build()
}

fn tabs(settings: &gio::Settings) -> adw::ViewStack {
    let stack = adw::ViewStack::new();
    let live = daemon::live_widgets();

    let pointer = pointer::page(settings, &live.preview);
    stack.add_titled_with_icon(
        &pointer,
        Some("pointer"),
        &gettext("Pointer"),
        "find-location-symbolic",
    );

    let timer = timer::page(settings, &live.daemon);
    stack.add_titled_with_icon(&timer, Some("timer"), &gettext("Timer"), "alarm-symbolic");

    let details = adw::PreferencesPage::new();
    details.add(&live.details);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&details));
    let dialog = adw::Dialog::builder()
        .title(gettext("Device Details"))
        .content_width(460)
        .content_height(360)
        .child(&toolbar)
        .build();
    let presenter = presenter::page(settings, &live.presenter, &dialog, &live.details);
    stack.add_titled_with_icon(
        &presenter,
        Some("presenter"),
        &gettext("Presenter"),
        "net.sevenportals.Pointeur-symbolic",
    );
    stack
}

/// A row with a color button bound to a `#rrggbb` string key.
pub fn color_row(settings: &gio::Settings, key: &str, title: &str) -> adw::ActionRow {
    let button = gtk::ColorDialogButton::builder()
        .dialog(&gtk::ColorDialog::builder().with_alpha(false).build())
        .valign(gtk::Align::Center)
        .build();
    settings
        .bind(key, &button, "rgba")
        .mapping(|variant, _| {
            let text: String = variant.get()?;
            gdk::RGBA::parse(text.as_str()).ok().map(|c| c.to_value())
        })
        .set_mapping(|value, _| {
            let c: gdk::RGBA = value.get().ok()?;
            Some(rgb_hex(c.red(), c.green(), c.blue()).to_variant())
        })
        .build();

    let row = adw::ActionRow::builder().title(title).build();
    row.add_suffix(&button);
    row.set_activatable_widget(Some(&button));
    row
}

fn rgb_hex(r: f32, g: f32, b: f32) -> String {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(r), byte(g), byte(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_round_trip_as_hex() {
        assert_eq!(rgb_hex(0.0, 0.0, 0.0), "#000000");
        assert_eq!(rgb_hex(1.0, 1.0, 1.0), "#ffffff");
        assert_eq!(rgb_hex(0.451, 0.824, 0.086), "#73d216");
        assert_eq!(rgb_hex(-1.0, 2.0, 0.5), "#00ff80", "clamped");
    }
}
