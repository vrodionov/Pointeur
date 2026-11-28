//! The GNOME desktop backend: keeps Pointeur's GNOME Shell extension enabled and
//! tells the user when something stops the spotlight from appearing. See
//! `docs/ARCHITECTURE.md` §4 and §11 for the GNOME behavior this relies on.
//!
//! The decision is a pure function ([`assess`]); [`run`] gathers the facts over D-Bus
//! and re-assesses whenever GNOME Shell reports a relevant change.

// SPDX-License-Identifier: Apache-2.0

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use pointeur_dbus::API_VERSION;
use tracing::{debug, info, warn};
use zbus::fdo::DBusProxy;
use zbus::names::BusName;
use zbus::proxy;
use zbus::zvariant::OwnedValue;

use crate::notify::{Notice, Notifier};
use pointeur_dbus::i18n::{fill, gettext};

pub const EXTENSION_UUID: &str = "pointeur@sevenportals.net";
const SHELL_SIDE_NAME: &str = "net.sevenportals.Pointeur.Shell";
/// GNOME Shell loads extensions shortly after login; don't judge before that.
const STARTUP_GRACE: Duration = Duration::from_secs(5);
/// Lets a burst of state changes settle before re-assessing.
const SETTLE: Duration = Duration::from_millis(500);
/// Retry delays while GNOME Shell doesn't answer yet.
const RETRY_MIN: Duration = Duration::from_secs(2);
const RETRY_MAX: Duration = Duration::from_secs(30);

#[proxy(
    interface = "org.gnome.Shell.Extensions",
    default_service = "org.gnome.Shell.Extensions",
    default_path = "/org/gnome/Shell/Extensions"
)]
trait ShellExtensions {
    fn get_extension_info(&self, uuid: &str) -> zbus::Result<HashMap<String, OwnedValue>>;
    fn enable_extension(&self, uuid: &str) -> zbus::Result<bool>;

    #[zbus(signal)]
    fn extension_state_changed(
        &self,
        uuid: String,
        state: HashMap<String, OwnedValue>,
    ) -> zbus::Result<()>;

    #[zbus(property)]
    fn user_extensions_enabled(&self) -> zbus::Result<bool>;

    #[zbus(property)]
    fn shell_version(&self) -> zbus::Result<String>;
}

#[proxy(
    interface = "net.sevenportals.Pointeur.Shell1",
    default_service = "net.sevenportals.Pointeur.Shell",
    default_path = "/net/sevenportals/Pointeur/Shell"
)]
trait ShellSide {
    #[zbus(property)]
    fn api_version(&self) -> zbus::Result<u32>;
}

/// GNOME Shell's extension states (`misc/extensionUtils.js`, GNOME 51).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtState {
    Active,
    Inactive,
    Error,
    OutOfDate,
    Downloading,
    Initialized,
    Deactivating,
    Activating,
    Unknown(i64),
}

impl ExtState {
    fn from_number(n: f64) -> Self {
        match n as i64 {
            1 => Self::Active,
            2 => Self::Inactive,
            3 => Self::Error,
            4 => Self::OutOfDate,
            5 => Self::Downloading,
            6 => Self::Initialized,
            7 => Self::Deactivating,
            8 => Self::Activating,
            other => Self::Unknown(other),
        }
    }
}

/// What GNOME Shell tells us about the extension.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtInfo {
    pub state: ExtState,
    /// The user's on/off setting (in `enabled-extensions`), separate from whether GNOME
    /// is running it right now: on the lock screen it's paused but still enabled.
    pub enabled: bool,
    pub error: String,
}

/// Everything [`assess`] needs.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    pub user_extensions_enabled: bool,
    /// `None`: GNOME Shell doesn't know the extension (installed during this session).
    pub extension: Option<ExtInfo>,
    /// Whether the extension has been seen enabled on this account before (then a
    /// disabled extension was the user's choice, and isn't overridden).
    pub enabled_before: bool,
    /// The API version the extension publishes, if it's running.
    pub shell_side_api: Option<u32>,
    pub shell_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Everything is fine (or in progress): withdraw any setup notice.
    Fine,
    /// Enable the extension (first time only).
    Enable,
    /// Tell the user about this problem.
    Warn(Notice),
}

fn notice(key: &str, summary: String, body: String) -> Action {
    Action::Warn(Notice {
        key: key.to_owned(),
        summary,
        body,
    })
}

/// Decides what to do about the desktop side.
pub fn assess(f: &Facts) -> Action {
    if !f.user_extensions_enabled {
        return notice(
            "extensions-off",
            gettext("Pointeur can't show the pointer"),
            gettext("GNOME extensions are turned off. Turn them on in the Extensions app."),
        );
    }
    let Some(ext) = &f.extension else {
        return notice(
            "relogin",
            gettext("Finish setting up Pointeur"),
            gettext("Log out and back in once to activate the pointer."),
        );
    };
    match ext.state {
        ExtState::Active => match f.shell_side_api {
            Some(v) if v != API_VERSION => notice(
                "version",
                gettext("Finish updating Pointeur"),
                gettext("Log out and back in once to finish the update."),
            ),
            // Not yet published (just starting), or matching: fine.
            _ => Action::Fine,
        },
        ExtState::Activating | ExtState::Downloading => Action::Fine,
        ExtState::Initialized | ExtState::Inactive | ExtState::Deactivating => {
            if ext.enabled {
                // Paused by GNOME (lock screen) or about to start: not a problem.
                Action::Fine
            } else if f.enabled_before {
                notice(
                    "disabled",
                    gettext("Pointeur's pointer is turned off"),
                    gettext(
                        "Its GNOME Shell extension is disabled. Turn on “Pointeur” in the Extensions app to see the pointer.",
                    ),
                )
            } else {
                Action::Enable
            }
        }
        ExtState::Error => notice(
            "error",
            gettext("Pointeur's pointer failed to load"),
            if ext.error.is_empty() {
                gettext("Its GNOME Shell extension reported an error.")
            } else {
                fill(
                    &gettext("Its GNOME Shell extension reported: {error}"),
                    &[("error", &ext.error)],
                )
            },
        ),
        ExtState::OutOfDate => notice(
            "out-of-date",
            gettext("Pointeur needs an update"),
            fill(
                &gettext("This version doesn't support GNOME Shell {version}."),
                &[("version", &f.shell_version)],
            ),
        ),
        ExtState::Unknown(n) => {
            debug!("unknown extension state {n}");
            Action::Fine
        }
    }
}

/// Marker file: the extension has been enabled (by Pointeur or the user) at least once
/// on this account.
fn enabled_before_marker() -> PathBuf {
    let state_home = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state")
        });
    state_home.join("pointeur/extension-enabled-once")
}

/// Watches GNOME Shell and keeps the extension usable. Runs until the connection closes.
/// `moves_cursor`: set to whether the extension runs and speaks our API (so it can move
/// the cursor for Pointeur), after every check.
pub async fn run(
    connection: zbus::Connection,
    notifier: Arc<Notifier>,
    moves_cursor: tokio::sync::watch::Sender<bool>,
) {
    if let Err(e) = watch(&connection, &notifier, &moves_cursor).await {
        warn!("GNOME desktop checks stopped: {e}");
    }
    moves_cursor.send_replace(false);
}

async fn watch(
    connection: &zbus::Connection,
    notifier: &Notifier,
    moves_cursor: &tokio::sync::watch::Sender<bool>,
) -> zbus::Result<()> {
    let extensions = ShellExtensionsProxy::builder(connection)
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await?;
    let dbus = DBusProxy::new(connection).await?;

    // Subscribe only to the signals we need, filtered by the bus (match rules on
    // arg0). An unfiltered NameOwnerChanged stream receives every name change on the
    // bus: at login that's a flood, and a zbus stream that isn't read fast enough
    // fills up and stalls the whole connection, including pointeurd's own D-Bus
    // service. (That happened: after login pointeurd stopped answering.)
    let mut state_changes = extensions
        .receive_extension_state_changed_with_args(&[(0, EXTENSION_UUID)])
        .await?;
    let mut shell_owner = dbus
        .receive_name_owner_changed_with_args(&[(0, "org.gnome.Shell.Extensions")])
        .await?;
    let mut side_owner = dbus
        .receive_name_owner_changed_with_args(&[(0, SHELL_SIDE_NAME)])
        .await?;

    tokio::time::sleep(STARTUP_GRACE).await;
    let mut retry_delay = RETRY_MIN;
    loop {
        let retry = match gather(connection, &extensions).await {
            Ok(facts) => {
                moves_cursor.send_if_modified(|v| {
                    let ok = facts.shell_side_api == Some(API_VERSION);
                    std::mem::replace(v, ok) != ok
                });
                act(&facts, &extensions, notifier).await;
                retry_delay = RETRY_MIN;
                None
            }
            // GNOME Shell not up yet, or restarting: try again soon, and on any change.
            Err(e) => {
                moves_cursor.send_if_modified(|v| std::mem::replace(v, false));
                info!("GNOME Shell not ready ({e}); retrying in {retry_delay:?}");
                let delay = retry_delay;
                retry_delay = (retry_delay * 2).min(RETRY_MAX);
                Some(delay)
            }
        };

        tokio::select! {
            Some(_) = state_changes.next() => {}
            Some(_) = shell_owner.next() => {}
            Some(_) = side_owner.next() => {}
            () = sleep_or_pending(retry) => {}
            else => return Ok(()),
        }
        tokio::time::sleep(SETTLE).await;
    }
}

async fn sleep_or_pending(delay: Option<Duration>) {
    match delay {
        Some(d) => tokio::time::sleep(d).await,
        None => std::future::pending().await,
    }
}

async fn gather(
    connection: &zbus::Connection,
    extensions: &ShellExtensionsProxy<'_>,
) -> zbus::Result<Facts> {
    let info = extensions.get_extension_info(EXTENSION_UUID).await?;
    let extension = info
        .get("state")
        .and_then(|v| f64::try_from(v).ok())
        .map(|n| ExtInfo {
            state: ExtState::from_number(n),
            enabled: info
                .get("enabled")
                .and_then(|v| bool::try_from(v).ok())
                .unwrap_or(false),
            error: info
                .get("error")
                .and_then(|v| String::try_from(v.clone()).ok())
                .unwrap_or_default(),
        });

    let shell_side_api = match connection_has_owner(connection, SHELL_SIDE_NAME).await {
        true => match ShellSideProxy::builder(connection)
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .await
        {
            Ok(proxy) => proxy.api_version().await.ok(),
            Err(_) => None,
        },
        false => None,
    };

    Ok(Facts {
        user_extensions_enabled: extensions.user_extensions_enabled().await?,
        extension,
        enabled_before: enabled_before_marker().exists(),
        shell_side_api,
        shell_version: extensions.shell_version().await.unwrap_or_default(),
    })
}

async fn connection_has_owner(connection: &zbus::Connection, name: &str) -> bool {
    let Ok(dbus) = DBusProxy::new(connection).await else {
        return false;
    };
    let Ok(name) = BusName::try_from(name) else {
        return false;
    };
    dbus.name_has_owner(name).await.unwrap_or(false)
}

async fn act(facts: &Facts, extensions: &ShellExtensionsProxy<'_>, notifier: &Notifier) {
    if facts.extension.as_ref().is_some_and(|e| e.enabled) && !facts.enabled_before {
        remember_enabled();
    }
    match assess(facts) {
        Action::Fine => notifier.set_setup_problem(None).await,
        Action::Warn(notice) => notifier.set_setup_problem(Some(notice)).await,
        Action::Enable => {
            info!("enabling the GNOME Shell extension {EXTENSION_UUID}");
            match extensions.enable_extension(EXTENSION_UUID).await {
                Ok(true) => {
                    remember_enabled();
                    notifier.set_setup_problem(None).await;
                }
                Ok(false) | Err(_) => {
                    notifier
                        .set_setup_problem(Some(Notice {
                            key: "enable-failed".into(),
                            summary: gettext("Pointeur couldn't turn on its pointer"),
                            body: gettext("Turn on “Pointeur” in the Extensions app."),
                        }))
                        .await;
                }
            }
        }
    }
}

fn remember_enabled() {
    let marker = enabled_before_marker();
    if let Some(dir) = marker.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&marker, b"") {
        warn!("can't write {}: {e}", marker.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(state: Option<ExtState>) -> Facts {
        Facts {
            user_extensions_enabled: true,
            extension: state.map(|state| ExtInfo {
                state,
                enabled: state == ExtState::Active,
                error: String::new(),
            }),
            enabled_before: false,
            shell_side_api: Some(API_VERSION),
            shell_version: "51.1".into(),
        }
    }

    fn key(action: Action) -> String {
        match action {
            Action::Warn(n) => n.key,
            other => panic!("expected a warning, got {other:?}"),
        }
    }

    #[test]
    fn active_and_matching_is_fine() {
        assert_eq!(assess(&facts(Some(ExtState::Active))), Action::Fine);
    }

    #[test]
    fn active_before_the_extension_publishes_its_name_is_fine() {
        let mut f = facts(Some(ExtState::Active));
        f.shell_side_api = None;
        assert_eq!(assess(&f), Action::Fine);
    }

    #[test]
    fn version_mismatch_asks_for_relogin() {
        let mut f = facts(Some(ExtState::Active));
        f.shell_side_api = Some(API_VERSION + 1);
        assert_eq!(key(assess(&f)), "version");
    }

    #[test]
    fn unknown_extension_asks_for_relogin() {
        assert_eq!(key(assess(&facts(None))), "relogin");
    }

    #[test]
    fn first_time_enables() {
        assert_eq!(assess(&facts(Some(ExtState::Initialized))), Action::Enable);
        assert_eq!(assess(&facts(Some(ExtState::Inactive))), Action::Enable);
    }

    #[test]
    fn respects_a_user_who_disabled_it() {
        let mut f = facts(Some(ExtState::Initialized));
        f.enabled_before = true;
        assert_eq!(key(assess(&f)), "disabled");
    }

    #[test]
    fn paused_by_gnome_is_not_a_problem() {
        // Lock screen: GNOME deactivates the extension but it stays enabled.
        for state in [
            ExtState::Inactive,
            ExtState::Deactivating,
            ExtState::Initialized,
        ] {
            let mut f = facts(Some(state));
            f.enabled_before = true;
            f.extension.as_mut().unwrap().enabled = true;
            assert_eq!(assess(&f), Action::Fine, "{state:?}");
        }
    }

    #[test]
    fn extensions_switched_off_globally_wins() {
        let mut f = facts(Some(ExtState::Active));
        f.user_extensions_enabled = false;
        assert_eq!(key(assess(&f)), "extensions-off");
    }

    #[test]
    fn errors_are_reported_with_details() {
        let mut f = facts(Some(ExtState::Error));
        f.extension.as_mut().unwrap().error = "boom".into();
        match assess(&f) {
            Action::Warn(n) => assert!(n.body.contains("boom")),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            key(assess(&facts(Some(ExtState::OutOfDate)))),
            "out-of-date"
        );
    }

    #[test]
    fn transitional_states_wait() {
        assert_eq!(assess(&facts(Some(ExtState::Activating))), Action::Fine);
        assert_eq!(assess(&facts(Some(ExtState::Downloading))), Action::Fine);
    }

    #[test]
    fn maps_gnome_state_numbers() {
        assert_eq!(ExtState::from_number(1.0), ExtState::Active);
        assert_eq!(ExtState::from_number(6.0), ExtState::Initialized);
        assert_eq!(ExtState::from_number(99.0), ExtState::Unknown(99));
    }
}
