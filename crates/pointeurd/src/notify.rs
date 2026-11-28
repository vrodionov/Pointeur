//! Desktop notifications through `org.freedesktop.Notifications`.
//!
//! Every notification is also logged, so problems show up in the journal even when
//! no notification server is reachable.

// SPDX-License-Identifier: Apache-2.0

use std::collections::{HashMap, HashSet};

use tokio::sync::Mutex;
use tracing::{info, warn};
use zbus::proxy;
use zbus::zvariant::Value;

#[proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Value<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;

    fn close_notification(&self, id: u32) -> zbus::Result<()>;
}

/// A problem worth telling the user about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// Identifies the problem, so the same one isn't shown twice.
    pub key: String,
    pub summary: String,
    pub body: String,
}

#[derive(Default)]
struct State {
    /// The current desktop-setup problem, if any, and its notification ID.
    setup: Option<(Notice, u32)>,
    /// One-off notices already shown in this run.
    shown_once: HashSet<String>,
}

pub struct Notifier {
    connection: zbus::Connection,
    state: Mutex<State>,
}

impl Notifier {
    pub fn new(connection: zbus::Connection) -> Self {
        Self {
            connection,
            state: Mutex::new(State::default()),
        }
    }

    /// Sets the current desktop-setup problem: shows it if it's new, replaces the
    /// previous one, or withdraws it when `None`.
    pub async fn set_setup_problem(&self, notice: Option<Notice>) {
        let mut state = self.state.lock().await;
        let previous = state.setup.take();
        match (previous, notice) {
            (Some((old, id)), Some(new)) if old == new => state.setup = Some((old, id)),
            (previous, Some(new)) => {
                let replaces = previous.map_or(0, |(_, id)| id);
                let id = self.send(&new, replaces).await;
                state.setup = Some((new, id));
            }
            (Some((old, id)), None) => {
                info!("resolved: {}", old.summary);
                self.close(id).await;
            }
            (None, None) => {}
        }
    }

    /// Shows a notice once per run (keyed by `notice.key`).
    pub async fn once(&self, notice: Notice) {
        let mut state = self.state.lock().await;
        if state.shown_once.insert(notice.key.clone()) {
            self.send(&notice, 0).await;
        }
    }

    async fn send(&self, notice: &Notice, replaces: u32) -> u32 {
        warn!("{}: {}", notice.summary, notice.body);
        let proxy = match NotificationsProxy::new(&self.connection).await {
            Ok(proxy) => proxy,
            Err(e) => {
                warn!("can't reach the notification service: {e}");
                return 0;
            }
        };
        let hints = HashMap::from([
            (
                "desktop-entry",
                Value::from("net.sevenportals.Pointeur.Preferences"),
            ),
            ("urgency", Value::U8(1)),
        ]);
        match proxy
            .notify(
                "Pointeur",
                replaces,
                "net.sevenportals.Pointeur",
                &notice.summary,
                &notice.body,
                &[],
                hints,
                -1,
            )
            .await
        {
            Ok(id) => id,
            Err(e) => {
                warn!("can't show notification: {e}");
                0
            }
        }
    }

    async fn close(&self, id: u32) {
        if id == 0 {
            return;
        }
        if let Ok(proxy) = NotificationsProxy::new(&self.connection).await {
            let _ = proxy.close_notification(id).await;
        }
    }
}
