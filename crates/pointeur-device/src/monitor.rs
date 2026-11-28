//! Finds presenters, reads their input, and runs the spot logic.
//!
//! [`spawn`] starts background tasks on the current tokio runtime and returns a
//! [`MonitorHandle`] (for manual spot control) and a receiver of [`Event`]s.
//!
//! - Discovery: an initial scan of `/dev/input`, then inotify on that directory for
//!   hotplug. Each `eventN` node is identified through sysfs
//!   (`/sys/class/input/eventN/device/id/{vendor,product}`); only nodes that match a
//!   supported [`Model`] are ever opened.
//! - Permissions: udev applies the user's access shortly *after* a node appears, so a
//!   new node may briefly be unreadable. Hotplugged nodes are retried when inotify
//!   reports the permission change (`IN_ATTRIB`), and only reported as
//!   [`Event::Unreadable`] if they are still unreadable after a grace period.
//! - Reading: one task per node, read-only, never grabbed, so the presenter's keys
//!   keep reaching the focused app.

// SPDX-License-Identifier: Apache-2.0

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use evdev::{Device, EventType};
use futures_util::StreamExt;
use inotify::{Inotify, WatchMask};
use tokio::sync::mpsc;
use tracing::{debug, warn};

use crate::models::{self, Model};
use crate::spot::{SpotChange, SpotConfig, SpotLogic};

const INPUT_DIR: &str = "/dev/input";
const SYSFS_INPUT_DIR: &str = "/sys/class/input";
/// How long a hotplugged node may stay unreadable before it's reported.
const PERMISSION_GRACE: Duration = Duration::from_secs(2);

// Raw Linux input codes (linux/input-event-codes.h).
const REL_X: u16 = 0x00;
const REL_Y: u16 = 0x01;
/// Up, PageUp, Left, Right, Down, PageDown.
const SLIDE_KEYS: [u16; 6] = [103, 104, 105, 106, 108, 109];
/// Right, Down, PageDown.
const NEXT_KEYS: [u16; 3] = [106, 108, 109];
/// The top button's click (the Spotlight's mouse node).
const BTN_LEFT: u16 = 0x110;

/// A button press on a presenter, e.g. to start the presentation timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// The top button (pointer) clicked. Holding it to point shows as
    /// [`SpotChange::Pointing`] instead.
    Top,
    Next,
    Back,
}

impl Press {
    /// From a Linux key code (slide keys and BTN_LEFT).
    fn from_code(code: u16) -> Option<Self> {
        match code {
            BTN_LEFT => Some(Self::Top),
            c if NEXT_KEYS.contains(&c) => Some(Self::Next),
            c if SLIDE_KEYS.contains(&c) => Some(Self::Back),
            _ => None,
        }
    }
}

/// A connected presenter. Its input nodes (keyboard, mouse, ...) are grouped into one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresenterInfo {
    /// Stable identity while connected: the device's unique ID or physical path.
    pub key: String,
    pub model: &'static Model,
    /// The kernel's device name, e.g. "Logitech USB Receiver".
    pub name: String,
}

/// Something the daemon may want to react to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Connected(PresenterInfo),
    Disconnected(PresenterInfo),
    /// A supported presenter's node exists but can't be opened: usually the udev rule
    /// is missing, or another program changed the permissions.
    Unreadable {
        path: PathBuf,
        model: &'static Model,
    },
    Spot(SpotChange),
    /// A button pressed (from the input nodes; keyboard nodes can be grabbed by key
    /// remappers, see [`crate::keys`] for the other source of Next/Back).
    Press(Press),
}

#[derive(Debug)]
enum Command {
    SetSpot(bool),
    Held(bool),
    Moved,
}

/// Controls a running monitor. Dropping every handle doesn't stop the monitor; it
/// stops when the event receiver is dropped.
#[derive(Debug, Clone)]
pub struct MonitorHandle {
    commands: mpsc::Sender<Command>,
}

impl MonitorHandle {
    /// Forces the spot on (manual, no timeout) or off.
    pub async fn set_spot(&self, on: bool) {
        let _ = self.commands.send(Command::SetSpot(on)).await;
    }

    /// The presenter reports its pointing button held or released (HID++): the spot
    /// shows from press to release. See [`crate::spot`].
    pub async fn set_held(&self, held: bool) {
        let _ = self.commands.send(Command::Held(held)).await;
    }

    /// The presenter moved, as reported over HID++ (raw motion): it doesn't move the
    /// cursor natively then, so this stands in for its motion events.
    pub async fn moved(&self) {
        let _ = self.commands.send(Command::Moved).await;
    }
}

/// Messages from the helper tasks to the core task.
#[derive(Debug)]
enum Internal {
    Motion {
        node: PathBuf,
        at: Instant,
    },
    SlideKey {
        at: Instant,
        code: u16,
        pressed: bool,
    },
    NodeLost {
        node: PathBuf,
        reason: String,
    },
    /// A node appeared or changed permissions (from inotify).
    Candidate {
        node: PathBuf,
        report_unreadable: bool,
    },
    NodeRemoved {
        node: PathBuf,
    },
}

/// Starts the monitor on the current tokio runtime.
///
/// Fails only if `/dev/input` can't be watched; missing presenters are not an error.
pub fn spawn(config: SpotConfig) -> io::Result<(MonitorHandle, mpsc::Receiver<Event>)> {
    let (event_tx, event_rx) = mpsc::channel(64);
    let (command_tx, command_rx) = mpsc::channel(8);
    let (internal_tx, internal_rx) = mpsc::channel(256);

    let inotify = Inotify::init()?;
    inotify.watches().add(
        INPUT_DIR,
        WatchMask::CREATE | WatchMask::ATTRIB | WatchMask::DELETE,
    )?;
    tokio::spawn(watch_input_dir(inotify, internal_tx.clone()));

    let core = Core {
        spot: SpotLogic::new(config),
        nodes: HashMap::new(),
        presenters: HashMap::new(),
        reported_unreadable: HashSet::new(),
        events: event_tx,
        internal: internal_tx,
    };
    tokio::spawn(core.run(internal_rx, command_rx));

    Ok((
        MonitorHandle {
            commands: command_tx,
        },
        event_rx,
    ))
}

struct OpenNode {
    presenter_key: String,
    leaky: bool,
}

struct Core {
    spot: SpotLogic,
    nodes: HashMap<PathBuf, OpenNode>,
    /// Connected presenters and how many of their nodes are open.
    presenters: HashMap<String, (PresenterInfo, usize)>,
    reported_unreadable: HashSet<PathBuf>,
    events: mpsc::Sender<Event>,
    internal: mpsc::Sender<Internal>,
}

impl Core {
    async fn run(
        mut self,
        mut internal: mpsc::Receiver<Internal>,
        mut commands: mpsc::Receiver<Command>,
    ) {
        self.initial_scan().await;
        let mut commands_open = true;

        loop {
            let deadline = self.spot.deadline();
            tokio::select! {
                Some(msg) = internal.recv() => self.handle(msg).await,
                cmd = commands.recv(), if commands_open => match cmd {
                    Some(Command::SetSpot(on)) => {
                        let change = self.spot.force(on);
                        self.emit_spot(change).await;
                    }
                    Some(Command::Held(held)) => {
                        let change = self.spot.hold(Instant::now(), held);
                        self.emit_spot(change).await;
                    }
                    Some(Command::Moved) => {
                        let change = self.spot.motion(Instant::now(), false);
                        self.emit_spot(change).await;
                    }
                    None => commands_open = false,
                },
                () = sleep_until(deadline), if deadline.is_some() => {
                    let change = self.spot.tick(Instant::now());
                    self.emit_spot(change).await;
                }
            }
            if self.events.is_closed() {
                debug!("event receiver dropped; stopping monitor");
                return;
            }
        }
    }

    async fn initial_scan(&mut self) {
        let entries = match fs::read_dir(INPUT_DIR) {
            Ok(entries) => entries,
            Err(e) => {
                warn!("can't list {INPUT_DIR}: {e}");
                return;
            }
        };
        for entry in entries.flatten() {
            self.try_attach(&entry.path(), true).await;
        }
    }

    async fn handle(&mut self, msg: Internal) {
        match msg {
            Internal::Motion { node, at } => {
                let leaky = self.nodes.get(&node).is_some_and(|n| n.leaky);
                let change = self.spot.motion(at, leaky);
                self.emit_spot(change).await;
            }
            Internal::SlideKey { at, code, pressed } => {
                if code != BTN_LEFT {
                    self.spot.slide_key(at);
                }
                if pressed && let Some(press) = Press::from_code(code) {
                    self.emit(Event::Press(press)).await;
                }
            }
            Internal::Candidate {
                node,
                report_unreadable,
            } => self.try_attach(&node, report_unreadable).await,
            Internal::NodeRemoved { node } => {
                self.reported_unreadable.remove(&node);
            }
            Internal::NodeLost { node, reason } => {
                debug!("{}: closed ({reason})", node.display());
                self.detach(&node).await;
            }
        }
    }

    /// Opens `path` if it's an unopened input node of a supported presenter.
    async fn try_attach(&mut self, path: &Path, report_unreadable: bool) {
        if self.nodes.contains_key(path) {
            return;
        }
        let Some(model) = presenter_model(path) else {
            return; // not a presenter: never opened
        };

        let device = match Device::open(path) {
            Ok(device) => device,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                if report_unreadable {
                    if self.reported_unreadable.insert(path.to_owned()) {
                        warn!("{}: {} found but not readable", path.display(), model.name);
                        self.emit(Event::Unreadable {
                            path: path.to_owned(),
                            model,
                        })
                        .await;
                    }
                } else {
                    // Freshly hotplugged: udev may not have granted access yet.
                    // inotify will report the permission change; if that never comes,
                    // check once more after a grace period and report then.
                    let internal = self.internal.clone();
                    let node = path.to_owned();
                    tokio::spawn(async move {
                        tokio::time::sleep(PERMISSION_GRACE).await;
                        let _ = internal
                            .send(Internal::Candidate {
                                node,
                                report_unreadable: true,
                            })
                            .await;
                    });
                }
                return;
            }
            Err(e) => {
                debug!("{}: can't open: {e}", path.display());
                return;
            }
        };

        self.reported_unreadable.remove(path);
        let name = device.name().unwrap_or(model.name).to_owned();
        let key = presenter_key(&device, path);
        let stream = match device.into_event_stream() {
            Ok(stream) => stream,
            Err(e) => {
                warn!("{}: can't read events: {e}", path.display());
                return;
            }
        };
        tokio::spawn(read_node(path.to_owned(), stream, self.internal.clone()));
        debug!("{}: reading ({name})", path.display());

        self.nodes.insert(
            path.to_owned(),
            OpenNode {
                presenter_key: key.clone(),
                leaky: model.leaks_motion_after_slide_keys,
            },
        );
        let entry = self.presenters.entry(key.clone()).or_insert_with(|| {
            let info = PresenterInfo {
                key: key.clone(),
                model,
                name,
            };
            (info, 0)
        });
        entry.1 += 1;
        if entry.1 == 1 {
            let info = entry.0.clone();
            debug!("connected: {} ({})", info.model.name, info.key);
            self.emit(Event::Connected(info)).await;
        }
    }

    async fn detach(&mut self, path: &Path) {
        let Some(node) = self.nodes.remove(path) else {
            return;
        };
        let Some((info, count)) = self.presenters.get_mut(&node.presenter_key) else {
            return;
        };
        *count -= 1;
        if *count > 0 {
            return;
        }
        let info = info.clone();
        self.presenters.remove(&node.presenter_key);
        debug!("disconnected: {} ({})", info.model.name, info.key);
        self.emit(Event::Disconnected(info)).await;

        // Don't leave a motion-triggered spot hanging without a presenter. A manual
        // spot (no deadline) stays: it doesn't depend on a presenter.
        if self.presenters.is_empty() && self.spot.deadline().is_some() {
            let change = self.spot.force(false);
            self.emit_spot(change).await;
        }
    }

    async fn emit_spot(&self, change: Option<SpotChange>) {
        if let Some(change) = change {
            debug!("spot {change:?}");
            self.emit(Event::Spot(change)).await;
        }
    }

    async fn emit(&self, event: Event) {
        let _ = self.events.send(event).await;
    }
}

/// Sleeps until `deadline`, or forever if there is none (the caller guards that branch).
async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(d) => tokio::time::sleep_until(tokio::time::Instant::from_std(d)).await,
        None => std::future::pending().await,
    }
}

/// Reads one node until it disappears, forwarding motion and slide keys.
async fn read_node(
    node: PathBuf,
    mut stream: evdev::EventStream,
    internal: mpsc::Sender<Internal>,
) {
    loop {
        let ev = match stream.next_event().await {
            Ok(ev) => ev,
            Err(e) => {
                let _ = internal
                    .send(Internal::NodeLost {
                        node,
                        reason: e.to_string(),
                    })
                    .await;
                return;
            }
        };
        let at = Instant::now();
        let msg = match ev.event_type() {
            EventType::RELATIVE if ev.code() == REL_X || ev.code() == REL_Y => Internal::Motion {
                node: node.clone(),
                at,
            },
            // value: 1 = press, 0 = release, 2 = auto-repeat (ignored)
            EventType::KEY
                if (SLIDE_KEYS.contains(&ev.code()) || ev.code() == BTN_LEFT)
                    && ev.value() != 2 =>
            {
                Internal::SlideKey {
                    at,
                    code: ev.code(),
                    pressed: ev.value() == 1,
                }
            }
            _ => continue,
        };
        if internal.send(msg).await.is_err() {
            return; // core stopped
        }
    }
}

/// Watches /dev/input and turns inotify events into candidates for the core.
async fn watch_input_dir(inotify: Inotify, internal: mpsc::Sender<Internal>) {
    let mut stream = match inotify.into_event_stream([0u8; 4096]) {
        Ok(stream) => stream,
        Err(e) => {
            warn!("hotplug disabled: can't watch {INPUT_DIR}: {e}");
            return;
        }
    };
    while let Some(event) = stream.next().await {
        let event = match event {
            Ok(event) => event,
            Err(e) => {
                warn!("hotplug watch failed: {e}");
                return;
            }
        };
        let Some(name) = event.name else { continue };
        if !name.to_string_lossy().starts_with("event") {
            continue;
        }
        let node = Path::new(INPUT_DIR).join(&name);
        let msg = if event.mask.contains(inotify::EventMask::DELETE) {
            Internal::NodeRemoved { node }
        } else {
            Internal::Candidate {
                node,
                report_unreadable: false,
            }
        };
        if internal.send(msg).await.is_err() {
            return;
        }
    }
}

/// Identifies a /dev/input/eventN node through sysfs, without opening it.
fn presenter_model(node: &Path) -> Option<&'static Model> {
    let name = node.file_name()?.to_str()?;
    if !name.starts_with("event") {
        return None;
    }
    let id_dir = Path::new(SYSFS_INPUT_DIR).join(name).join("device/id");
    let read_hex = |file: &str| {
        fs::read_to_string(id_dir.join(file))
            .ok()
            .and_then(|s| u16::from_str_radix(s.trim(), 16).ok())
    };
    models::lookup(read_hex("vendor")?, read_hex("product")?)
}

/// Groups a presenter's nodes: Bluetooth devices have a unique ID; USB receiver nodes
/// share a physical path up to the last "/inputN".
fn presenter_key(device: &Device, node: &Path) -> String {
    if let Some(uniq) = device.unique_name().filter(|u| !u.is_empty()) {
        return uniq.to_owned();
    }
    match device.physical_path() {
        Some(phys) => phys_group(phys).to_owned(),
        None => node.display().to_string(),
    }
}

fn phys_group(phys: &str) -> &str {
    match phys.rsplit_once('/') {
        Some((base, last)) if last.starts_with("input") => base,
        _ => phys,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receiver_nodes_share_a_group() {
        assert_eq!(
            phys_group("usb-0000:c5:00.0-2/input0"),
            "usb-0000:c5:00.0-2"
        );
        assert_eq!(
            phys_group("usb-0000:c5:00.0-2/input2"),
            "usb-0000:c5:00.0-2"
        );
        assert_eq!(phys_group("aa:bb:cc:dd:ee:ff"), "aa:bb:cc:dd:ee:ff");
    }

    #[test]
    fn non_event_nodes_are_never_presenters() {
        assert_eq!(presenter_model(Path::new("/dev/input/mice")), None);
        assert_eq!(presenter_model(Path::new("/dev/input/by-id")), None);
    }
}
