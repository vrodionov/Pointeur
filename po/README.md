# Translations

Pointeur uses gettext with one text domain, `pointeur`, for every part: the
preferences app, `pointeurd` (tray and notifications), the GNOME Shell extension
and the app launcher. The language follows the session, as in any GNOME app.

To add or update a language:

1. `tools/update-po.sh` extracts the strings into `po/pointeur.pot` and updates the
   existing `po/<lang>.po` files.
2. New language: `msginit -i po/pointeur.pot -l <lang> -o po/<lang>.po --no-translator`,
   and add `<lang>` to `po/LINGUAS`.
3. Translate `po/<lang>.po` (Gtranslator, Poedit, or any text editor). Keep the
   `{placeholders}` as they are; they may move within the sentence.
4. `tools/update-po.sh --check` validates the catalogs.

`make` compiles them; `make install` puts them in
`<prefix>/share/locale/<lang>/LC_MESSAGES/pointeur.mo`. The launcher and the AppStream
metadata are translated from the same catalogs.
