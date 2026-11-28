//! An async HID++ connection over a hidraw node.
//!
//! One reader thread does blocking reads of every report from the node (a thread rather
//! than tokio's `AsyncFd`, whose safe constructor is deprecated and whose replacement is
//! `unsafe`, which this workspace forbids). Answers to our requests (matched by
//! device index, feature index and function/software ID) complete the waiting request;
//! everything else (device notifications, answers to other programs such as Solaar) goes
//! to the notification channel. That channel never blocks the reader: if it's full,
//! messages are dropped and logged (a blocked reader would stall every request).

// SPDX-License-Identifier: Apache-2.0

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Mutex, mpsc, oneshot};
use tracing::{debug, warn};

use super::message::{Message, error_name};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const NOTIFICATION_QUEUE: usize = 128;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// No answer in time (device asleep, out of range, or busy).
    Timeout,
    /// The device answered with a HID++ error code.
    Protocol(u8),
    /// The connection is closed (device unplugged).
    Closed,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Timeout => write!(f, "no answer (device asleep or out of range?)"),
            Self::Protocol(code) => write!(f, "HID++ error {code:#04x} ({})", error_name(*code)),
            Self::Closed => write!(f, "connection closed"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

struct Pending {
    request: Message,
    reply: oneshot::Sender<Result<Message, Error>>,
}

struct Inner {
    path: PathBuf,
    writer: std::sync::Mutex<File>,
    pending: std::sync::Mutex<Option<Pending>>,
    /// One request at a time: HID++ devices handle requests sequentially anyway.
    serial: Mutex<()>,
}

#[derive(Clone)]
pub struct Connection {
    inner: Arc<Inner>,
}

impl Connection {
    /// Opens a hidraw node. Unsolicited messages arrive on the returned receiver; the
    /// connection stays open while either the `Connection` or the receiver is alive and
    /// the device is present.
    pub fn open(path: &Path) -> io::Result<(Self, mpsc::Receiver<Message>)> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_CLOEXEC)
            .open(path)?;
        let reader = file.try_clone()?;
        let inner = Arc::new(Inner {
            path: path.to_owned(),
            writer: std::sync::Mutex::new(file),
            pending: std::sync::Mutex::new(None),
            serial: Mutex::new(()),
        });
        let (tx, rx) = mpsc::channel(NOTIFICATION_QUEUE);
        let thread_inner = inner.clone();
        std::thread::Builder::new()
            .name("hidpp-reader".into())
            .spawn(move || read_loop(&thread_inner, reader, &tx))?;
        Ok((Self { inner }, rx))
    }

    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// Sends `request` and waits for its answer.
    pub async fn request(&self, request: Message) -> Result<Message, Error> {
        let _serial = self.inner.serial.lock().await;
        let (reply_tx, reply_rx) = oneshot::channel();
        *self.inner.pending.lock().expect("not poisoned") = Some(Pending {
            request: request.clone(),
            reply: reply_tx,
        });

        if let Err(e) = self.write(&request.encode()) {
            self.inner.pending.lock().expect("not poisoned").take();
            return Err(e.into());
        }
        let result = match tokio::time::timeout(REQUEST_TIMEOUT, reply_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(Error::Closed),
            Err(_) => Err(Error::Timeout),
        };
        self.inner.pending.lock().expect("not poisoned").take();
        result
    }

    /// A HID++ report is at most 20 bytes; hidraw writes complete immediately.
    fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let n = self
            .inner
            .writer
            .lock()
            .expect("not poisoned")
            .write(bytes)?;
        if n == bytes.len() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "short write: {n} of {} bytes",
                bytes.len()
            )))
        }
    }
}

fn read_loop(inner: &Inner, mut reader: File, notifications: &mpsc::Sender<Message>) {
    let mut buf = [0u8; 64];
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                debug!("{}: closed ({e})", inner.path.display());
                break;
            }
        };
        let Some(message) = Message::decode(&buf[..n]) else {
            continue;
        };

        // An answer (or error) for our pending request?
        {
            let mut pending = inner.pending.lock().expect("not poisoned");
            if let Some(p) = pending.as_ref() {
                let outcome = if message.answers(&p.request) {
                    Some(Ok(message.clone()))
                } else {
                    message
                        .error_for(&p.request)
                        .map(|code| Err(Error::Protocol(code)))
                };
                if let Some(outcome) = outcome {
                    let p = pending.take().expect("checked above");
                    let _ = p.reply.send(outcome);
                    continue;
                }
            }
        }

        match notifications.try_send(message) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(m)) => {
                warn!(
                    "{}: HID++ notification dropped (queue full): {m:?}",
                    inner.path.display()
                );
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
    }
    // Wake a waiting request, if any: the device is gone.
    if let Some(p) = inner.pending.lock().expect("not poisoned").take() {
        let _ = p.reply.send(Err(Error::Closed));
    }
}
