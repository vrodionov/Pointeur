//! Tries HID++ on a connected Logitech Spotlight: prints its details and battery, diverts
//! "Switch Highlight" and reports each double-click of the top button.
//! `cargo run -p pointeur-device --example hidpp [seconds]` (default 60)   (RUST_LOG=pointeur_device=debug for more)

// SPDX-License-Identifier: Apache-2.0

use std::time::{Duration, Instant};

use pointeur_device::hidpp::{self, HidppCommand, HidppEvent};
use pointeur_device::models::MODELS;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "pointeur_device=info".into()),
        )
        .init();

    let Some((model, (node, index))) = MODELS
        .iter()
        .find_map(|m| hidpp::find_node(m).map(|n| (m, n)))
    else {
        eprintln!("No presenter with HID++ found (or no permission to its hidraw node).");
        std::process::exit(1);
    };
    println!(
        "{} at {} (device index {index:#04x})",
        model.name,
        node.display()
    );

    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let session = hidpp::spawn_session(node, index, true, tx);
    let seconds: u64 = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(60);
    let start = Instant::now();
    println!("Double-click and hold the top button a few times ({seconds} s)…");
    let deadline = tokio::time::sleep(Duration::from_secs(seconds));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            Some(event) = rx.recv() => {
                let t = start.elapsed().as_secs_f64();
                match event {
                    HidppEvent::Ready(info) => println!("{t:7.3}s  ready: {info:?}"),
                    HidppEvent::Battery(b) => println!("{t:7.3}s  battery: {}% ({:?})", b.level, b.status),
                    HidppEvent::SwitchHighlight => println!("{t:7.3}s  DOUBLE-CLICK"),
                    HidppEvent::Unreachable => println!("{t:7.3}s  ASLEEP/AWAY"),
                    HidppEvent::Motion { dx, dy } => println!("{t:7.3}s  motion {dx:+} {dy:+}"),
                    HidppEvent::Hold(held) => println!("{t:7.3}s  {}", if held { "HOLD" } else { "RELEASE" }),
                }
            }
            () = &mut deadline => break,
        }
    }
    session.send(HidppCommand::Divert(false));
    tokio::time::sleep(Duration::from_millis(500)).await;
    println!("Restored default reporting.");
}
