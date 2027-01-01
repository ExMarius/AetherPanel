#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! AetherPanel: native desktop panel for Minecraft servers, in pure Rust.

mod app;
mod auth;
mod backups;
mod cf_tunnel;
mod config;
mod ddns;
mod disk_usage;
mod e4mc;
mod files;
mod java;
mod models;
mod nip44;
mod portmap;
mod relay;
mod static_relay;
mod playit;
mod paper;
mod players;
mod minecraft_status;
mod nostr_publish;
mod remote_directory;
mod remote_access;
mod server_manager;
mod ui;
mod update;
mod vanilla_announce;
mod webrtc_bridge;

use std::time::Duration;

use anyhow::Context;
use eframe::egui;
use tracing_subscriber::EnvFilter;

fn main() -> anyhow::Result<()> {
    // rustls is built without a bundled crypto provider; install ring once.
    paper::ensure_crypto_provider();

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .compact()
        .init();

    // CI only: runs the WebRTC host against a local port. See interop/README.md.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--webrtc-bridge-selftest") {
        return webrtc_bridge::run_selftest(&args[2..]);
    }

    // Headless tunnel relay (see relay.rs): run this on any cheap/free VPS
    // with a public address, then point AETHER_RELAY_URL/TOKEN at it.
    if args.get(1).map(String::as_str) == Some("--relay-server") {
        let listen = args.get(2).cloned().unwrap_or_else(|| "0.0.0.0:9000".to_string());
        let token = args.get(3).cloned().unwrap_or_default();
        if token.is_empty() {
            eprintln!("usage: aetherpanel --relay-server <listen-addr> <token>");
            return Ok(());
        }
        let addr: std::net::SocketAddr = listen.parse().context("bad listen address")?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .context("cannot start the async runtime")?;
        return runtime.block_on(relay::run_server(addr, token));
    }

    // Static-address relay (see static_relay.rs): run this on a VPS with
    // a fixed public address; member panels connect outbound to it and
    // players always join the same <host>:<public-port> address.
    if args.get(1).map(String::as_str) == Some("--static-relay-server") {
        let config_path = args.get(2).cloned().unwrap_or_else(|| "relay.toml".to_string());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .context("cannot start the async runtime")?;
        return runtime
            .block_on(static_relay::run_server(std::path::Path::new(&config_path)));
    }

    // All blocking I/O (Java processes, logs, downloads, sysinfo) runs here,
    // never on the UI thread. Two worker threads keep RAM usage low.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("aether-io")
        .enable_all()
        .build()
        .context("cannot start the async runtime")?;

    // Allows `tokio::spawn` inside the eframe app constructor.
    let _runtime_guard = runtime.enter();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("AetherPanel")
            .with_app_id("AetherPanel")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([920.0, 600.0]),
        centered: true,
        ..Default::default()
    };

    eframe::run_native(
        "AetherPanel",
        options,
        Box::new(|cc| Ok(Box::new(app::AetherApp::new(cc)))),
    )
    .map_err(|err| anyhow::anyhow!("cannot start the AetherPanel window: {err}"))?;

    runtime.shutdown_timeout(Duration::from_secs(2));
    Ok(())
}
