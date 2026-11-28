//! Prints presenter events: `cargo run -p pointeur-device --example monitor`.
//! Set RUST_LOG=pointeur_device=debug for more detail.

// SPDX-License-Identifier: Apache-2.0

use std::time::Instant;

use pointeur_device::{Event, SpotConfig};

#[tokio::main]
async fn main() -> std::io::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "pointeur_device=info".into()),
        )
        .init();

    let (_handle, mut events) = pointeur_device::spawn(SpotConfig::default())?;
    let start = Instant::now();
    println!("Watching for presenters. Plug/unplug, point, press Next/Back; Ctrl+C to stop.");

    loop {
        tokio::select! {
            Some(event) = events.recv() => {
                let t = start.elapsed().as_secs_f64();
                match event {
                    Event::Connected(p) => println!("{t:>8.3}s  connected     {} [{}] ({})", p.name, p.model.name, p.key),
                    Event::Disconnected(p) => println!("{t:>8.3}s  disconnected  {} ({})", p.model.name, p.key),
                    Event::Unreadable { path, model } => println!("{t:>8.3}s  UNREADABLE    {} [{}]: is the udev rule installed?", path.display(), model.name),
                    Event::Spot(change) => println!("{t:>8.3}s  spot {change:?}"),
                    Event::Press(p) => println!("{t:>8.3}s  press {p:?}"),
                }
            }
            _ = tokio::signal::ctrl_c() => return Ok(()),
        }
    }
}
