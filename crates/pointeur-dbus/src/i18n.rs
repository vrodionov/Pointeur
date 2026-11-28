//! Translations, through gettext with the system's catalogs (GNOME's usual way): the
//! language follows the session (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`). Every
//! part of Pointeur uses the one text domain, `pointeur` (the GNOME Shell extension
//! too, through its `gettext-domain`).
//!
//! Strings with values use named placeholders, so translators can move them:
//! `fill(&gettext("Show {mode} Now"), &[("mode", label)])`. Strings that must be
//! listed before they're translated (tables) are marked with [`n_`].

// SPDX-License-Identifier: Apache-2.0

use gettextrs::{LocaleCategory, bind_textdomain_codeset, bindtextdomain, setlocale, textdomain};
pub use gettextrs::{gettext, ngettext, pgettext};

/// The text domain: `<locale dir>/<lang>/LC_MESSAGES/pointeur.mo`.
pub const DOMAIN: &str = "pointeur";

/// Where the catalogs are installed (set by the packaging), unless
/// `POINTEUR_LOCALEDIR` says otherwise at run time (development, tests).
const LOCALE_DIR: &str = match option_env!("POINTEUR_LOCALEDIR") {
    Some(dir) => dir,
    None => "/usr/share/locale",
};

/// Sets the locale from the environment and selects Pointeur's catalog. Call once, at
/// start, before any text is shown. Failures leave the text in English.
pub fn init() {
    let _ = setlocale(LocaleCategory::LcAll, "");
    let dir = std::env::var("POINTEUR_LOCALEDIR").unwrap_or_else(|_| LOCALE_DIR.to_owned());
    let _ = bindtextdomain(DOMAIN, dir);
    let _ = bind_textdomain_codeset(DOMAIN, "UTF-8");
    let _ = textdomain(DOMAIN);
}

/// Marks a string for translation without translating it (for tables); translate it
/// with [`gettext`] where it's shown.
pub const fn n_(text: &str) -> &str {
    text
}

/// Replaces `{name}` placeholders in a translated string.
pub fn fill(text: &str, values: &[(&str, &str)]) -> String {
    values.iter().fold(text.to_owned(), |s, (name, value)| {
        s.replace(&format!("{{{name}}}"), value)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_named_placeholders_in_any_order() {
        assert_eq!(
            fill("Show {mode} Now", &[("mode", "Laser")]),
            "Show Laser Now"
        );
        assert_eq!(
            fill("{b} then {a}", &[("a", "1"), ("b", "2")]),
            "2 then 1",
            "translations may reorder"
        );
    }
}
