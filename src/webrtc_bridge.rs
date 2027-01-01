//! WebRTC host for the in-mod community client.
//!
//! A player who clicks a server in the Fabric list sends a WebRTC offer as a
//! NIP-44 encrypted direct Nostr event. This module answers it and connects
//! the data channel to the Minecraft server on `127.0.0.1`. The only server
//! reachable through it is one that is Online and listed right now: `set_target`
//! is called when the server starts announcing and `remove_target` when it stops.
//!
//! Relays and players are untrusted. Every event is checked (id, BIP-340
//! signature, NIP-44 decryption, addressee). Limits: concurrent sessions, offers
//! per sender per minute, frame size, setup and idle timeouts.
//!
//! STUN is used by default (see `stun_urls`) so that server-reflexive candidates
//! are offered. STUN only discovers public addresses; it never relays traffic.
//! A public demo TURN relay is also configured by default (see `turn_servers`)
//! so two peers behind restrictive NATs still meet; a configured TURN wins.
//! When no path works the session fails with `direct_connection_failed`.
//! `AETHER_STUN_URLS=none` disables STUN.
//!
//! The player has one more fallback after the direct leg: an `e4mc_open`
//! request is answered with the domain of a public e4mc relay tunnel (see
//! `crate::e4mc`), so the game can ride the relay instead of the slow
//! byte stream over the Nostr relays. `AETHER_E4MC=off` disables it.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD as BASE64_STANDARD, URL_SAFE_NO_PAD},
};
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpStream, UdpSocket},
    sync::{broadcast, mpsc},
    task::JoinHandle,
};
use tokio_tungstenite::{connect_async, tungstenite::Message as WsMessage};
use webrtc::api::APIBuilder;
use webrtc::data_channel::RTCDataChannel;
use webrtc::data_channel::data_channel_message::DataChannelMessage;
use webrtc::ice_transport::ice_candidate::{RTCIceCandidate, RTCIceCandidateInit};
use webrtc::ice_transport::ice_connection_state::RTCIceConnectionState;
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;

use crate::nostr_publish::{self, Identity};
use crate::{nip44, remote_directory};

/// Must match `NostrProtocol.APP_ID`-based self topic in the Fabric client.
const SELF_TOPIC_SEED: &str = "aetherpanel-self-v1:";
/// The Fabric client names its data channel this way.
const CHANNEL_LABEL: &str = "aetherpanel";
/// Second data channel carrying voice datagrams (Simple Voice Chat style UDP),
/// forwarded opaquely to a local UDP socket.
const VOICE_CHANNEL_LABEL: &str = "aether-voice";
const DEFAULT_VOICE_PORT: u16 = 24454;
const MAX_VOICE_PACKET: usize = 8192;
/// Frame kinds, as in `DataChannelBridge` in the Fabric client.
const KIND_DATA: u8 = 0;
const KIND_EOF: u8 = 1;
const KIND_CLOSE: u8 = 2;

const RELAY_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const RELAY_RECONNECT_DELAY: Duration = Duration::from_secs(30);
/// Offers older than this are not replayed when the panel reconnects.
const LOOKBACK_SECS: u64 = 3600;
const MAX_CONTENT_BYTES: usize = 96 * 1024;
const MAX_SEEN_EVENTS: usize = 2048;

/// Limits. A player who exceeds them gets a `bye` with a reason code. These
/// are admission ceilings, not capacity promises: what actually limits a
/// busy host is its CPU/RAM, its uplink, and the public relays carrying the
/// fallback streams, so they sit well above what one panel host serves.
const MAX_SESSIONS: usize = 512;
const MAX_SESSIONS_PER_SERVER: usize = 256;
const MAX_OFFERS_PER_MINUTE: u32 = 20;
const MAX_TRACKED_SENDERS: usize = 1024;
/// Candidates may reach the panel before their offer. Only this many are kept.
const MAX_PENDING_KEYS: usize = 512;
const MAX_PENDING_CANDIDATES: usize = 128;
const MAX_FRAME_BYTES: usize = 64 * 1024;
// Data-channel messages are capped at 1000 payload bytes on purpose. A
// login configuration burst arrives as one large TCP read; sending it as a
// single SCTP message forces fragmentation, and on paths whose effective
// MTU is smaller than the fragment size (PPPoE, tunnels, TURN relay
// overhead) those fragments vanish into a PMTU black hole: the ordered
// stream stalls forever at exactly that byte count while small packets
// sail through. Sub-MTU messages make fragmentation a non-issue on every
// path. Throughput cost is negligible for Minecraft traffic.
const TCP_CHUNK_BYTES: usize = 1000;
const CHANNEL_QUEUE: usize = 256;
/// Public STUN servers, used when `AETHER_STUN_URLS` is not set.
const DEFAULT_STUN_URLS: &str = "stun:stun.l.google.com:19302,stun:stun.cloudflare.com:3478";

/// No TURN relay by default. The public demo relay that used to be the
/// default was removed after field tests: it is geographically far from
/// the players (hundreds of ms of ping) and its allocations die
/// mid-session, taking game and voice down together. Direct srflx/host
/// pairs carry the normal case and the e4mc tunnel is the relay fallback,
/// so a relay is only used when the operator configures a TURN server
/// they trust (AETHER_TURN_URL with credentials; `none` disables).
/// Reason sent to the player when no direct path could be built.
const REASON_DIRECT_FAILED: &str = "direct_connection_failed";
const OUTBOX_QUEUE: usize = 512;

const SETUP_TIMEOUT: Duration = Duration::from_secs(45);
/// Minecraft clients send keep-alives every 15 seconds, so 90 seconds of silence means the link is gone.
const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// How long a transient Disconnected state may last before the session ends.
const DISCONNECTED_GRACE: Duration = Duration::from_secs(15);

/// Relay-stream fallback framing: raw chunk size, sender window (frames),
/// and how long a frame may stay unacknowledged before it is resent.
const STREAM_CHUNK: usize = 8192;
const STREAM_WINDOW: usize = 128;
const STREAM_RETRANSMIT: Duration = Duration::from_millis(2500);
const MAX_STREAMS: usize = 256;
const WATCH_INTERVAL: Duration = Duration::from_secs(5);
const LOCAL_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Session key used by `--webrtc-bridge-selftest`.
const SELFTEST_SESSION: &str = "selftest";

type Activity = Arc<Mutex<Instant>>;
type Tasks = Arc<Mutex<Vec<JoinHandle<()>>>>;

struct Signal {
    kind: String,
    value: Value,
}

struct ActiveSession {
    target: String,
    tx: mpsc::UnboundedSender<Signal>,
}

#[derive(Default)]
struct State {
    /// Public server session -> local Minecraft port, only while the server is Online and listed.
    targets: HashMap<String, (u16, String)>,
    /// Public server session -> router-mapped public endpoint (host, port),
    /// offered to joining players over the encrypted signaling channel.
    mapped_endpoints: HashMap<String, (String, u16)>,
    /// Public server session -> (host IPv6, local Minecraft port). A routed
    /// IPv6 address needs no mapping and bypasses IPv4 CGNAT entirely.
    ipv6_endpoints: HashMap<String, (String, u16)>,
    /// Public server session -> (relay host, relay public port) from our own
    /// tunnel relay (`AETHER_RELAY_URL`); works behind CGNAT by construction.
    relay_endpoints: HashMap<String, (String, u16)>,
    /// Public server session -> Cloudflare quick-tunnel URL (`AETHER_CF_TUNNEL`),
    /// offered to players like any other endpoint; works behind CGNAT.
    cf_endpoints: HashMap<String, String>,
    /// "sender/session" -> running session.
    sessions: HashMap<String, ActiveSession>,
    /// "sender/session" -> relay-stream sender (the no-direct-path fallback).
    streams: HashMap<String, mpsc::UnboundedSender<Value>>,
    /// Candidates that arrived before their offer, keyed like `sessions`.
    pending: HashMap<String, Vec<Signal>>,
    /// Window start and offer count per sender.
    offers: HashMap<String, (Instant, u32)>,
    /// Event ids already handled. Relays may send the same event more than once.
    seen: HashSet<String>,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();
static OUTBOX: OnceLock<broadcast::Sender<String>> = OnceLock::new();
static STARTED: OnceLock<()> = OnceLock::new();
static PORTMAP_NOTIFY: OnceLock<tokio::sync::Notify> = OnceLock::new();

fn portmap_notify() -> &'static tokio::sync::Notify {
    PORTMAP_NOTIFY.get_or_init(tokio::sync::Notify::new)
}

/// Wakes the background port mapper (new/removed server target).
fn wake_portmap() {
    portmap_notify().notify_one();
}
static API: OnceLock<Arc<webrtc::api::API>> = OnceLock::new();

fn state() -> MutexGuard<'static, State> {
    STATE
        .get_or_init(|| Mutex::new(State::default()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn outbox() -> &'static broadcast::Sender<String> {
    OUTBOX.get_or_init(|| broadcast::channel(OUTBOX_QUEUE).0)
}

fn api() -> Arc<webrtc::api::API> {
    API.get_or_init(|| Arc::new(APIBuilder::new().build())).clone()
}

/// Lets offers for this server session in. Call when the server is Online and listed.
/// Optional panel-console sink: (server_id, line) is shown in that server's
/// console view. Bridge tracing goes to stdout, which a GUI launch discards,
/// so transport milestones are mirrored here where the operator actually looks.
static LOG_SINK: Mutex<Option<Arc<dyn Fn(&str, &str) + Send + Sync>>> = Mutex::new(None);

/// Registers the panel console sink. Calling it again replaces the sink.
pub fn set_log_sink(sink: Arc<dyn Fn(&str, &str) + Send + Sync>) {
    *LOG_SINK.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(sink);
}

fn console_log(server_id: &str, line: &str) {
    if server_id.is_empty() {
        return;
    }
    let guard = LOG_SINK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(sink) = guard.as_ref() {
        sink(server_id, line);
    }
}

fn server_id_for(listing: &str) -> String {
    state()
        .targets
        .get(listing)
        .map(|(_, server_id)| server_id.clone())
        .unwrap_or_default()
}

pub fn set_target(session: &str, server_id: &str, port: u16) {
    state().targets.insert(session.to_string(), (port, server_id.to_string()));
    wake_portmap();
}

/// Refuses new offers for this server session. Running sessions end when the server closes its socket.
pub fn remove_target(session: &str) {
    let mut st = state();
    st.targets.remove(session);
    st.mapped_endpoints.remove(session);
    st.ipv6_endpoints.remove(session);
    st.relay_endpoints.remove(session);
    st.cf_endpoints.remove(session);
}

/// Starts one signaling listener per relay. Calling it again has no effect.
pub fn start(relays: Vec<String>, identity: Arc<Identity>) {
    if STARTED.set(()).is_err() {
        return;
    }
    // Stable per-install identity used by the free panel tunnel
    // service to allocate this panel's fixed public port.
    let tunnel_identity = identity.pubkey.clone();
    // Background router port mapping: asks the home router (PCP, then
    // NAT-PMP, then UPnP) to forward each listed server's Minecraft port,
    // so players connect directly like a port-forwarded server instead of
    // hole-punching through symmetric NATs. Runs forever; failures are
    // silent and the other join legs carry on without it.
    tokio::spawn(async move {
        loop {
            let targets: Vec<(String, u16)> = {
                let st = state();
                st.targets
                    .iter()
                    .map(|(session, (port, _))| (session.clone(), *port))
                    .collect()
            };
            let host_ipv6 = crate::portmap::host_ipv6().await;
            for (session, port) in targets {
                match crate::portmap::map_tcp_port(port).await {
                    Some(endpoint) => {
                        let value = (endpoint.host.clone(), endpoint.port);
                        let changed = {
                            let mut st = state();
                            let previous = st.mapped_endpoints.insert(session.clone(), value.clone());
                            previous.as_ref() != Some(&value)
                        };
                        if changed {
                            tracing::info!(
                                "[portmap] server {session} reachable directly at {}:{}",
                                value.0,
                                value.1
                            );
                            console_log(
                                &server_id_for(&session),
                                &format!(
                                    "[Community] Router port opened ({}:{}): players now connect directly, like a port-forwarded server.",
                                    value.0, value.1
                                ),
                            );
                        }
                    }
                    None => {
                        state().mapped_endpoints.remove(&session);
                    }
                }
                match host_ipv6 {
                    Some(ipv6) => {
                        let value = (ipv6.to_string(), port);
                        let changed = {
                            let mut st = state();
                            let previous = st.ipv6_endpoints.insert(session.clone(), value.clone());
                            previous.as_ref() != Some(&value)
                        };
                        if changed {
                            tracing::info!(
                                "[portmap] server {session} reachable over public IPv6 [{}]:{}",
                                value.0,
                                value.1
                            );
                            console_log(
                                &server_id_for(&session),
                                &format!(
                                    "[Community] Public IPv6 found ([{}]:{}): players connect directly, bypassing CGNAT.",
                                    value.0, value.1
                                ),
                            );
                        }
                    }
                    None => {
                        state().ipv6_endpoints.remove(&session);
                    }
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(1200)) => {}
                _ = portmap_notify().notified() => {}
            }
        }
    });
    // Own tunnel relay agents (optional, AETHER_RELAY_URL/TOKEN): the panel
    // dials out to our relay server (see relay.rs) and gets a public port
    // per listed server, offered to players like any mapped endpoint. This
    // is the CGNAT-proof leg; without the env vars nothing changes.
    if let Some((relay_url, guest_host, relay_token)) = crate::relay::config_from_env() {
        tokio::spawn(async move {
            let mut agents: std::collections::HashMap<String, (u16, tokio::task::AbortHandle)> =
                std::collections::HashMap::new();
            loop {
                let targets: Vec<(String, u16)> = {
                    let st = state();
                    st.targets
                        .iter()
                        .map(|(session, (port, _))| (session.clone(), *port))
                        .collect()
                };
                let stale: Vec<String> = agents
                    .keys()
                    .filter(|session| {
                        !targets
                            .iter()
                            .any(|(t, p)| t == *session && *p == agents[*session].0)
                    })
                    .cloned()
                    .collect();
                for session in stale {
                    if let Some((_, handle)) = agents.remove(&session) {
                        handle.abort();
                    }
                    state().relay_endpoints.remove(&session);
                }
                for (session, port) in targets {
                    if agents.contains_key(&session) {
                        continue;
                    }
                    let (report_tx, mut report_rx) =
                        tokio::sync::mpsc::unbounded_channel::<Option<crate::relay::AgentEndpoint>>();
                    let handle = tokio::spawn(crate::relay::run_agent(
                        relay_url.clone(),
                        guest_host.clone(),
                        relay_token.clone(),
                        port,
                        report_tx,
                    ));
                    agents.insert(session.clone(), (port, handle.abort_handle()));
                    let fwd_session = session.clone();
                    tokio::spawn(async move {
                        while let Some(update) = report_rx.recv().await {
                            match update {
                                Some(endpoint) => {
                                    let value = (endpoint.host.clone(), endpoint.port);
                                    let changed = {
                                        let mut st = state();
                                        let previous =
                                            st.relay_endpoints.insert(fwd_session.clone(), value.clone());
                                        previous.as_ref() != Some(&value)
                                    };
                                    if changed {
                                        tracing::info!(
                                            "[relay] server {fwd_session} reachable via relay at {}:{}",
                                            value.0,
                                            value.1
                                        );
                                        console_log(
                                            &server_id_for(&fwd_session),
                                            &format!(
                                                "[Community] Relay tunnel online ({}:{}): players connect through your relay, CGNAT-proof.",
                                                value.0, value.1
                                            ),
                                        );
                                    }
                                }
                                None => {
                                    state().relay_endpoints.remove(&fwd_session);
                                }
                            }
                        }
                        state().relay_endpoints.remove(&fwd_session);
                    });
                }
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        });
    }
    // Cloudflare quick tunnels (optional, AETHER_CF_TUNNEL=1): one automatic
    // trycloudflare URL per listed server — no account, no VPS, no router
    // changes. The URL is offered to players inside the encrypted DM only.
    if crate::cf_tunnel::enabled_from_env() {
        tokio::spawn(async move {
            let Some(binary) = crate::cf_tunnel::ensure_cloudflared().await else {
                tracing::warn!("[cf] no cloudflared binary available; Cloudflare leg disabled");
                return;
            };
            let mut tunnels: std::collections::HashMap<String, (u16, crate::cf_tunnel::QuickTunnel)> =
                std::collections::HashMap::new();
            loop {
                let targets: Vec<(String, u16, String)> = {
                    let st = state();
                    st.targets
                        .iter()
                        .map(|(session, (port, server_id))| (session.clone(), *port, server_id.clone()))
                        .collect()
                };
                let stale: Vec<String> = tunnels
                    .iter_mut()
                    .filter_map(|(session, (port, tunnel))| {
                        let wanted = targets.iter().find(|(t, _, _)| t == session);
                        match wanted {
                            None => Some(session.clone()),
                            Some((_, wanted_port, _)) if *wanted_port != *port => Some(session.clone()),
                            Some(_) if tunnel.exited() => Some(session.clone()),
                            Some(_) => None,
                        }
                    })
                    .collect();
                for session in stale {
                    if let Some((_, mut tunnel)) = tunnels.remove(&session) {
                        tunnel.kill();
                    }
                    state().cf_endpoints.remove(&session);
                }
                for (session, port, server_id) in targets {
                    if tunnels.contains_key(&session) {
                        continue;
                    }
                    match crate::cf_tunnel::start_quick_tunnel(&binary, port).await {
                        Ok(tunnel) => {
                            let url = tunnel.url.clone();
                            tunnels.insert(session.clone(), (port, tunnel));
                            state().cf_endpoints.insert(session.clone(), url.clone());
                            tracing::info!("[cf] server {session} reachable via Cloudflare at {url}");
                            console_log(
                                &server_id,
                                "[Community] Cloudflare tunnel online: players can join through Cloudflare — no port forwarding, no VPS.",
                            );
                        }
                        Err(err) => {
                            tracing::warn!("[cf] quick tunnel for {session} failed ({err:#}); will retry");
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        });
    }
    // Mod-free publishing: track each listed server's vanilla-connectable
    // addresses (mapped IPv4, public IPv6, relay port, e4mc domain) and
    // announce changes — always into the panel console, and to Discord
    // when AETHER_DISCORD_WEBHOOK is set. Stock Minecraft clients can use
    // these addresses directly; the mod remains the enhanced path.
    {
        let webhook = crate::vanilla_announce::webhook_from_env();
        tokio::spawn(async move {
            let mut prev: std::collections::HashMap<String, crate::vanilla_announce::ServerAddresses> =
                std::collections::HashMap::new();
            let mut e4mc_ensured: std::collections::HashSet<String> = std::collections::HashSet::new();
            let mut last_ddns: Option<(Option<String>, Option<String>, u16)> = None;
            let mut relay_task: Option<(
                String,
                tokio::task::AbortHandle,
                std::sync::Arc<std::sync::atomic::AtomicUsize>,
            )> = None;
            let mut playit_task: Option<(
                String,
                tokio::task::AbortHandle,
                std::sync::Arc<std::sync::Mutex<Vec<String>>>,
            )> = None;
            let mut tunnel_task: Option<(
                String,
                tokio::task::AbortHandle,
                std::sync::Arc<std::sync::atomic::AtomicUsize>,
                std::sync::Arc<std::sync::Mutex<Option<u16>>>,
            )> = None;
            let mut tunnel_idx: usize = 0;
            let mut tunnel_wait: u32 = 0;
            loop {
                // Re-read the persisted panel settings every cycle so edits
                // saved in the Community tab apply without a restart.
                let ddns = {
                    let config_path = crate::config::AppPaths::discover().config_file;
                    let persisted = crate::config::AppConfig::load(&config_path);
                    crate::ddns::resolve(crate::ddns::FileSettings {
                        duck_token: persisted.ddns_token.as_deref(),
                        duck_domains: persisted.ddns_domains.as_deref(),
                        cf_token: persisted.cf_token.as_deref(),
                        cf_zone: persisted.cf_zone_id.as_deref(),
                        cf_domain: persisted.cf_domain.as_deref(),
                    })
                };
                let base: Vec<(String, String, Vec<(String, String)>)> = {
                    let st = state();
                    st.targets
                        .iter()
                        .map(|(session, (_, server_id))| {
                            let mut addresses = Vec::new();
                            if let Some((host, port)) = st.mapped_endpoints.get(session) {
                                addresses.push((format!("{host}:{port}"), "direct".to_string()));
                            }
                            if let Some((host, port)) = st.ipv6_endpoints.get(session) {
                                addresses.push((
                                    format!("[{host}]:{port}"),
                                    "IPv6 direct".to_string(),
                                ));
                            }
                            if let Some((host, port)) = st.relay_endpoints.get(session) {
                                addresses.push((format!("{host}:{port}"), "our relay".to_string()));
                            }
                            (session.clone(), server_id.clone(), addresses)
                        })
                        .collect()
                };
                let ddns_ipv6: Option<std::net::Ipv6Addr> = base
                    .iter()
                    .flat_map(|(_, _, addresses)| addresses.iter())
                    .find_map(|(address, kind)| {
                        if kind.as_str() == "IPv6 direct" {
                            address
                                .trim_matches(|c| c == '[' || c == ']')
                                .parse()
                                .ok()
                        } else {
                            None
                        }
                    });
                let ddns_ipv4: Option<std::net::Ipv4Addr> = base
                    .iter()
                    .flat_map(|(_, _, addresses)| addresses.iter())
                    .find_map(|(address, kind)| {
                        if kind.as_str() == "direct" {
                            address.rsplit(':').next().and_then(|ip| ip.parse().ok())
                        } else {
                            None
                        }
                    });
                let ddns_port: u16 = {
                    let st = state();
                    st.targets
                        .values()
                        .next()
                        .map(|(port, _)| *port)
                        .unwrap_or(25565)
                };
                let target_ports: std::collections::HashMap<String, u16> = {
                    let st = state();
                    st.targets
                        .iter()
                        .map(|(session, (port, _))| (session.clone(), *port))
                        .collect()
                };
                // Static relay on the owner's VPS (fixed address that
                // replaces the rotating e4mc domain): keep the member
                // tunnel pool running while complete settings exist.
                // Re-read every cycle so Community-tab edits apply
                // without a restart.
                let relay_settings = {
                    let config_path = crate::config::AppPaths::discover().config_file;
                    let persisted = crate::config::AppConfig::load(&config_path);
                    let tunnel_text = persisted.relay_tunnel_port.map(|p| p.to_string());
                    let public_text = persisted.relay_public_port.map(|p| p.to_string());
                    crate::static_relay::resolve(crate::static_relay::FileSettings {
                        host: persisted.relay_host.as_deref(),
                        token: persisted.relay_token.as_deref(),
                        tunnel_port: tunnel_text.as_deref(),
                        public_port: public_text.as_deref(),
                    })
                };
                let relay_addr: Option<String> = match &relay_settings {
                    Some(settings) => {
                        let key = format!(
                            "{}|{}|{}|{}|{}",
                            settings.host, settings.tunnel_port, settings.public_port, settings.token,
                            ddns_port
                        );
                        let restart = relay_task
                            .as_ref()
                            .map(|(current_key, _, _)| current_key != &key)
                            .unwrap_or(true);
                        if restart {
                            if let Some((_, handle, _)) = relay_task.take() {
                                handle.abort();
                            }
                            let established =
                                std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
                            let client = crate::static_relay::ClientConfig {
                                host: settings.host.clone(),
                                tunnel_port: settings.tunnel_port,
                                token: settings.token.clone(),
                                public_port: settings.public_port,
                                local_port: ddns_port,
                                auto_identity: None,
                            };
                            let counter = established.clone();
                            let handle =
                                let assigned_slot =
                                    std::sync::Arc::new(std::sync::Mutex::new(None));
                                tokio::spawn(crate::static_relay::run_client(
                                    client,
                                    counter,
                                    assigned_slot,
                                ));
                            relay_task = Some((key, handle.abort_handle(), established));
                        }
                        let established = &relay_task.as_ref().unwrap().2;
                        if established.load(std::sync::atomic::Ordering::Relaxed) > 0 {
                            Some(crate::static_relay::display_address(
                                &settings.host,
                                settings.public_port,
                            ))
                        } else {
                            None
                        }
                    }
                    None => {
                        if let Some((_, handle, _)) = relay_task.take() {
                            handle.abort();
                        }
                        None
                    }
                };
                // playit.gg (fixed address, no VPS or domain needed):
                // keep the official agent running when a secret key is
                // configured, and publish its detected tunnel address —
                // or the manually pasted one, which always wins.
                let playit_settings = {
                    let config_path = crate::config::AppPaths::discover().config_file;
                    let persisted = crate::config::AppConfig::load(&config_path);
                    crate::playit::resolve(crate::playit::FileSettings {
                        secret: persisted.playit_secret_key.as_deref(),
                        address: persisted.playit_address.as_deref(),
                    })
                };
                let playit_addrs: Vec<String> = match &playit_settings {
                    Some(settings) => {
                        if let Some(secret) = &settings.secret {
                            let key = format!("playit|{secret}");
                            let restart = playit_task
                                .as_ref()
                                .map(|(current_key, _, _)| current_key != &key)
                                .unwrap_or(true);
                            if restart {
                                if let Some((_, handle, _)) = playit_task.take() {
                                    handle.abort();
                                }
                                let found = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                                let dir = crate::playit::agent_dir(
                                    &crate::config::AppPaths::discover().data_dir,
                                );
                                let found2 = found.clone();
                                let handle = tokio::spawn(crate::playit::run_manager(
                                    secret.clone(),
                                    dir,
                                    found2,
                                ));
                                playit_task = Some((key, handle.abort_handle(), found));
                            }
                        } else if let Some((_, handle, _)) = playit_task.take() {
                            handle.abort();
                        }
                        match &settings.address {
                            Some(address) => vec![address.clone()],
                            None => playit_task
                                .as_ref()
                                .map(|(_, _, found)| found.lock().unwrap().clone())
                                .unwrap_or_default(),
                        }
                    }
                    None => {
                        if let Some((_, handle, _)) = playit_task.take() {
                            handle.abort();
                        }
                        Vec::new()
                    }
                };
                // Free AetherPanel tunnel service (owner-operated
                // relays, zero configuration): the relay allocates
                // this panel identity a stable public port. Enabled
                // by default; rotates through the configured relay
                // endpoints when one stays unreachable.
                let tunnel_addr: Option<String> = {
                    let config_path = crate::config::AppPaths::discover().config_file;
                    let persisted = crate::config::AppConfig::load(&config_path);
                    let enabled = persisted.tunnel_enabled.unwrap_or(true);
                    let endpoints: Vec<String> = if persisted.tunnel_relays.is_empty() {
                        crate::static_relay::DEFAULT_RELAYS
                            .iter()
                            .map(|endpoint| endpoint.to_string())
                            .collect()
                    } else {
                        persisted.tunnel_relays.clone()
                    };
                    if !enabled || endpoints.is_empty() {
                        if let Some((_, handle, _, _)) = tunnel_task.take() {
                            handle.abort();
                        }
                        tunnel_idx = 0;
                        tunnel_wait = 0;
                        None
                    } else {
                        if tunnel_idx >= endpoints.len() {
                            tunnel_idx = 0;
                        }
                        let endpoint = endpoints[tunnel_idx].clone();
                        match crate::static_relay::parse_endpoint(&endpoint) {
                            None => {
                                if let Some((_, handle, _, _)) = tunnel_task.take() {
                                    handle.abort();
                                }
                                if endpoints.len() > 1 {
                                    tunnel_idx = (tunnel_idx + 1) % endpoints.len();
                                }
                                None
                            }
                            Some((host, tunnel_port)) => {
                                let key = format!(
                                    "paneltunnel|{host}|{tunnel_port}|{tunnel_identity}|{ddns_port}"
                                );
                                let needs_spawn = tunnel_task
                                    .as_ref()
                                    .map(|(current_key, _, _, _)| current_key != &key)
                                    .unwrap_or(true);
                                if needs_spawn {
                                    if let Some((_, handle, _, _)) = tunnel_task.take() {
                                        handle.abort();
                                    }
                                    tunnel_wait = 0;
                                    let established = std::sync::Arc::new(
                                        std::sync::atomic::AtomicUsize::new(0),
                                    );
                                    let assigned =
                                        std::sync::Arc::new(std::sync::Mutex::new(None));
                                    let client = crate::static_relay::ClientConfig {
                                        host: host.clone(),
                                        tunnel_port,
                                        token: String::new(),
                                        public_port: 0,
                                        local_port: ddns_port,
                                        auto_identity: Some(tunnel_identity.clone()),
                                    };
                                    let counter = established.clone();
                                    let assigned2 = assigned.clone();
                                    let handle = tokio::spawn(
                                        crate::static_relay::run_client(client, counter, assigned2),
                                    );
                                    tunnel_task =
                                        Some((key, handle.abort_handle(), established, assigned));
                                }
                                let established_now = tunnel_task
                                    .as_ref()
                                    .map(|(_, _, established, _)| {
                                        established.load(std::sync::atomic::Ordering::Relaxed)
                                    })
                                    .unwrap_or(0);
                                let assigned_now = tunnel_task
                                    .as_ref()
                                    .and_then(|(_, _, _, assigned)| *assigned.lock().unwrap());
                                if established_now > 0 {
                                    tunnel_wait = 0;
                                    assigned_now
                                        .map(|port| crate::static_relay::display_address(&host, port))
                                } else {
                                    tunnel_wait += 1;
                                    if tunnel_wait > 6 && endpoints.len() > 1 {
                                        tunnel_idx = (tunnel_idx + 1) % endpoints.len();
                                        tunnel_wait = 0;
                                        if let Some((_, handle, _, _)) = tunnel_task.take() {
                                            handle.abort();
                                        }
                                    }
                                    None
                                }
                            }
                        }
                    }
                };
                let curr: std::collections::HashMap<String, crate::vanilla_announce::ServerAddresses> = base
                    .into_iter()
                    .map(|(session, label, mut addresses)| {
                        if let Some(domain) = crate::e4mc::peek_domain(&session) {
                            if !addresses.iter().any(|(existing, _)| existing == &domain) {
                                addresses.push((domain, "e4mc relay".to_string()));
                            }
                        }
                        if let Some(addr) = &relay_addr {
                            if target_ports.get(&session).copied() == Some(ddns_port) {
                                addresses.insert(0, (addr.clone(), "static relay".to_string()));
                            }
                        }
                        if target_ports.get(&session).copied() == Some(ddns_port) {
                            for addr in playit_addrs.iter().rev() {
                                addresses.insert(0, (addr.clone(), "playit relay".to_string()));
                            }
                        }
                        if let Some(addr) = &tunnel_addr {
                            if target_ports.get(&session).copied() == Some(ddns_port) {
                                addresses.insert(0, (addr.clone(), "panel tunnel".to_string()));
                            }
                        }
                        if let Some(resolved) = &ddns {
                            let reachable = addresses
                                .iter()
                                .any(|(_, kind)| kind.as_str() == "direct" || kind.as_str() == "IPv6 direct");
                            if reachable {
                                for host in resolved.hostnames.iter().rev() {
                                    addresses.insert(0, (host.clone(), "DDNS direct".to_string()));
                                }
                            }
                        }
                        let entry = crate::vanilla_announce::ServerAddresses {
                            key: session.clone(),
                            label,
                            addresses,
                        };
                        (session, entry)
                    })
                    .collect();
                // Every listed server gets an e4mc tunnel (and thus a
                // universal mod-free address) even before anyone joins:
                // the client mod is abandoned, the vanilla address is the
                // primary join path now. AETHER_E4MC=off still opts out.
                e4mc_ensured.retain(|session| curr.contains_key(session));
                if crate::e4mc::enabled() {
                    for session in curr.keys() {
                        if !e4mc_ensured.insert(session.clone()) {
                            continue;
                        }
                        let listing = session.clone();
                        tokio::spawn(async move {
                            let lookup_listing = listing.clone();
                            let lookup: crate::e4mc::PortLookup = Arc::new(move || {
                                state()
                                    .targets
                                    .get(&lookup_listing)
                                    .map(|(port, _)| *port)
                            });
                            let server_id = server_id_for(&listing);
                            let log: crate::e4mc::LogSink =
                                Arc::new(move |line: &str| console_log(&server_id, line));
                            let _ = crate::e4mc::domain_for(&listing, lookup, log, voice_port()).await;
                        });
                    }
                }
                for announcement in crate::vanilla_announce::diff(&prev, &curr) {
                    if announcement.online {
                        console_log(
                            &announcement.label,
                            &format!(
                                "[Community] Vanilla join address(es): {}",
                                announcement
                                .addresses
                                .iter()
                                .map(|(address, _)| address.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                            ),
                        );
                    } else {
                        console_log(
                            &announcement.label,
                            "[Community] Server offline (no vanilla join address).",
                        );
                    }
                    if let Some(hook) = &webhook {
                        let content = crate::vanilla_announce::format_message(&announcement);
                        if let Err(err) = crate::vanilla_announce::post_discord(hook, &content).await {
                            tracing::warn!("[vanilla] Discord announcement failed: {err:#}");
                        }
                    }
                }
                if let Some(resolved) = &ddns {
                    let current = (
                        ddns_ipv4.map(|ip| ip.to_string()),
                        ddns_ipv6.map(|ip| ip.to_string()),
                        ddns_port,
                    );
                    if (current.0.is_some() || current.1.is_some())
                        && last_ddns.as_ref() != Some(&current)
                    {
                        match crate::ddns::update_resolved(
                            resolved,
                            ddns_ipv4,
                            ddns_ipv6,
                            ddns_port,
                        )
                        .await
                        {
                            Ok(()) => {
                                tracing::info!(
                                    "[ddns] updated ({:?} ipv4={:?} ipv6={:?} port={})",
                                    resolved.hostnames,
                                    current.0,
                                    current.1,
                                    current.2
                                );
                                last_ddns = Some(current);
                                if let Some(key) = curr.keys().next() {
                                    console_log(
                                        &server_id_for(key),
                                        &format!(
                                            "[Community] DDNS actualizat: {}",
                                            resolved.hostnames.join(", ")
                                        ),
                                    );
                                }
                            }
                            Err(err) => {
                                if let Some(key) = curr.keys().next() {
                                    console_log(
                                        &server_id_for(key),
                                        &format!("[Community] DDNS a eșuat: {err:#}"),
                                    );
                                }
                                tracing::warn!("[ddns] update failed: {err:#}");
                            }
                        }
                    }
                }
                if let Err(err) = crate::vanilla_announce::write_addresses_file(
                    std::path::Path::new(".aetherpanel/vanilla-addresses.txt"),
                    &curr,
                )
                .await
                {
                    tracing::warn!("[vanilla] cannot write the addresses file: {err:#}");
                }
                prev = curr;
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        });
    }
    for relay in relays {
        let identity = identity.clone();
        tokio::spawn(async move {
            loop {
                if let Err(err) = listen(&relay, &identity).await {
                    tracing::debug!("webrtc signaling via {relay}: {err:#}");
                }
                tokio::time::sleep(RELAY_RECONNECT_DELAY).await;
            }
        });
    }
}

/// Test entry point: `aetherpanel --webrtc-bridge-selftest <relay-url> <pubkey-file> <minecraft-port>`.
/// Runs this same host against a local port (a status stub in CI) until the process is stopped.
pub fn run_selftest(args: &[String]) -> Result<()> {
    let [relay, pubkey_file, port] = args else {
        bail!("usage: --webrtc-bridge-selftest <relay-url> <pubkey-file> <minecraft-port>");
    };
    let port: u16 = port.parse().context("invalid Minecraft port")?;
    let identity = Identity::generate()?;
    std::fs::write(pubkey_file, &identity.pubkey).context("cannot write the public key file")?;
    println!("[bridge] public key {}", identity.pubkey);
    set_target(SELFTEST_SESSION, "", port);
    let relay = relay.clone();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .context("cannot start the async runtime")?;
    runtime.block_on(async move {
        start(vec![relay], Arc::new(identity));
        std::future::pending::<()>().await;
    });
    Ok(())
}

/// `NostrProtocol.selfTopic(publicKey)`: base64url SHA-256 of the seeded string.
fn self_topic(pubkey: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(format!("{SELF_TOPIC_SEED}{pubkey}").as_bytes()))
}

fn now_secs() -> u64 {
    // Relay-corrected clock: a skewed system clock makes relays reject
    // every signed event with "created_at too late" (seen in the field).
    nostr_publish::corrected_now_secs()
}

fn is_hex_key(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

async fn listen(relay: &str, identity: &Arc<Identity>) -> Result<()> {
    nostr_publish::refresh_clock_offset_soon();
    let connected = tokio::time::timeout(RELAY_CONNECT_TIMEOUT, connect_async(relay))
        .await
        .context("relay connection timed out")?;
    let (mut socket, _) = connected.with_context(|| format!("cannot connect to {relay}"))?;
    let kind = nostr_publish::kind_for_topic(&self_topic(&identity.pubkey));
    let request = json!(["REQ", "webrtc-offers", {
        "kinds": [kind],
        "#p": [identity.pubkey.clone()],
        "since": now_secs().saturating_sub(LOOKBACK_SECS),
    }]);
    socket.send(WsMessage::Text(request.to_string().into())).await?;
    tracing::info!("webrtc signaling subscribed on {relay}");

    let mut outgoing = outbox().subscribe();
    loop {
        tokio::select! {
            frame = socket.next() => {
                let Some(frame) = frame else {
                    bail!("relay closed the connection");
                };
                if let WsMessage::Text(text) = frame.context("relay read failed")? {
                    handle_relay_reply(text.as_str(), relay);
                    handle_frame(text.as_str(), identity);
                }
            }
            out = outgoing.recv() => match out {
                Ok(text) => {
                    // Obey the relay's rate-limit cooldown: drop the event
                    // instead of sending into a ban.
                    if nostr_publish::relay_cooldown_remaining(relay).is_none() {
                        socket.send(WsMessage::Text(text.into())).await?;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            },
        }
    }
}

/// Learns rate-limit cooldowns and clock skew from relay ["OK", ...] replies.
fn handle_relay_reply(text: &str, relay: &str) {
    let Ok(Value::Array(parts)) = serde_json::from_str::<Value>(text) else {
        return;
    };
    if parts.first().and_then(Value::as_str) != Some("OK") {
        return;
    }
    if parts.get(2).and_then(Value::as_bool) == Some(false) {
        if let Some(reason) = parts.get(3).and_then(Value::as_str) {
            nostr_publish::note_relay_rejection(relay, reason);
        }
    }
}

fn handle_frame(text: &str, identity: &Arc<Identity>) {
    let Ok(Value::Array(parts)) = serde_json::from_str::<Value>(text) else {
        return;
    };
    if parts.len() < 3 || parts[0].as_str() != Some("EVENT") {
        return;
    }
    let event = &parts[2];
    let (Some(id), Some(from), Some(content)) = (
        event["id"].as_str(),
        event["pubkey"].as_str(),
        event["content"].as_str(),
    ) else {
        return;
    };
    if !is_hex_key(from) || content.len() > MAX_CONTENT_BYTES {
        tracing::debug!("webrtc event skipped: malformed sender or size");
        return;
    }
    {
        let mut st = state();
        if st.seen.contains(id) {
            return;
        }
        if st.seen.len() >= MAX_SEEN_EVENTS {
            st.seen.clear();
        }
        st.seen.insert(id.to_string());
    }
    let Some(parsed) = remote_directory::parse_event(event) else {
        tracing::debug!("webrtc event skipped: not a valid event");
        return;
    };
    let kind = nostr_publish::kind_for_topic(&self_topic(&identity.pubkey));
    if parsed.kind != u64::from(kind) || !remote_directory::verify(&parsed) {
        tracing::debug!("webrtc event skipped: wrong kind or bad signature");
        return;
    }
    let Ok(key) = nip44::conversation_key(&identity.secret_bytes(), from) else {
        tracing::debug!("webrtc event skipped: no conversation key");
        return;
    };
    let Ok(plain) = nip44::decrypt(&key, content) else {
        tracing::debug!("webrtc event skipped: cannot decrypt");
        return;
    };
    let Ok(message) = serde_json::from_str::<Value>(&plain) else {
        return;
    };
    // The sender named inside the message must be the signer, and we must be the addressee.
    if message["from"].as_str() != Some(from) || message["to"].as_str() != Some(identity.pubkey.as_str()) {
        tracing::debug!("webrtc event skipped: sender or addressee mismatch");
        return;
    }
    let Some(session) = message["session"].as_str() else {
        return;
    };
    if session.is_empty() || session.len() > 128 {
        return;
    }
    let signal = Signal {
        kind: message["type"].as_str().unwrap_or_default().to_string(),
        value: message.clone(),
    };
    tracing::debug!("webrtc {} received", signal.kind);
    let key = format!("{from}/{session}");
    let kind = signal.kind.clone();
    match kind.as_str() {
        "offer" => accept_offer(identity, from, session, key, signal),
        "candidate" => deliver(&key, signal),
        "candidates" => deliver(&key, signal),
        "tcp_open" => {
            // The player asks for the router-mapped direct endpoint. It is
            // sent only inside this encrypted, signed DM — never announced
            // publicly. Without a mapping there is simply no reply and the
            // player's other legs (WebRTC/e4mc/stream) carry the join.
            let server = message["server"].as_str().unwrap_or_default().to_string();
            let endpoint = state().mapped_endpoints.get(&server).cloned();
            if let Some((host, port)) = endpoint {
                let reply = json!({
                    "v": 1, "type": "tcp_endpoint", "from": identity.pubkey, "to": from,
                    "session": session, "name": host, "port": port, "server": server,
                });
                tracing::info!("webrtc tcp endpoint offered for {server}: {host}:{port}");
                let _ = publish(identity, from, &reply);
            }
            let ipv6 = state().ipv6_endpoints.get(&server).cloned();
            if let Some((host, port)) = ipv6 {
                let reply = json!({
                    "v": 1, "type": "tcp_endpoint", "from": identity.pubkey, "to": from,
                    "session": session, "name": host, "port": port, "server": server,
                });
                tracing::info!("webrtc tcp6 endpoint offered for {server}: [{host}]:{port}");
                let _ = publish(identity, from, &reply);
            }
            let relay_ep = state().relay_endpoints.get(&server).cloned();
            if let Some((host, port)) = relay_ep {
                let reply = json!({
                    "v": 1, "type": "tcp_endpoint", "from": identity.pubkey, "to": from,
                    "session": session, "name": host, "port": port, "server": server,
                });
                tracing::info!("webrtc relay endpoint offered for {server}: {host}:{port}");
                let _ = publish(identity, from, &reply);
            }
            let cf_url = state().cf_endpoints.get(&server).cloned();
            if let Some(url) = cf_url {
                let reply = json!({
                    "v": 1, "type": "cf_endpoint", "from": identity.pubkey, "to": from,
                    "session": session, "serverUrl": url, "server": server,
                });
                tracing::info!("webrtc cloudflare endpoint offered for {server}: {url}");
                let _ = publish(identity, from, &reply);
            }
        }
        "stream_open" => accept_stream(identity, from, session, key, signal),
        "e4mc_open" => accept_e4mc(identity, from, session, signal),
        "data" | "ack" => {
            route_stream(&key, &message);
        }
        "bye" => {
            if !route_stream(&key, &message) {
                deliver(&key, signal);
            }
        }
        _ => {}
    }
}

/// Decides whether an offer may start a session. Runs under the state lock, so the
/// slot is reserved in the same step as the check.
fn admit(st: &mut State, from: &str, server: &str, count_offer: bool) -> Result<u16, &'static str> {
    let now = Instant::now();
    if st.offers.len() >= MAX_TRACKED_SENDERS {
        st.offers.clear();
    }
    // Only the initial WebRTC offer consumes the per-minute budget. The e4mc
    // and relay-stream legs are continuations of a join the player already
    // started; counting them too would burn three tokens per join attempt
    // and lock the player out of every leg after two retries.
    if count_offer {
        let window = st.offers.entry(from.to_string()).or_insert((now, 0));
        if now.duration_since(window.0) >= Duration::from_secs(60) {
            *window = (now, 0);
        }
        if window.1 >= MAX_OFFERS_PER_MINUTE {
            return Err("rate_limited");
        }
        window.1 += 1;
    }
    let Some(port) = st.targets.get(server).map(|(port, _)| *port) else {
        return Err("not_listed");
    };
    if st.sessions.len() >= MAX_SESSIONS {
        return Err("busy");
    }
    let on_server = st.sessions.values().filter(|active| active.target == server).count();
    if on_server >= MAX_SESSIONS_PER_SERVER {
        return Err("busy");
    }
    Ok(port)
}

fn accept_offer(identity: &Arc<Identity>, from: &str, session: &str, key: String, signal: Signal) {
    let server = signal.value["server"].as_str().unwrap_or_default().to_string();
    let admitted = {
        let mut st = state();
        if st.sessions.contains_key(&key) {
            return;
        }
        match admit(&mut st, from, &server, true) {
            Err(reason) => Err(reason),
            Ok(port) => {
                let (tx, rx) = mpsc::unbounded_channel();
                let _ = tx.send(signal);
                for candidate in st.pending.remove(&key).unwrap_or_default() {
                    let _ = tx.send(candidate);
                }
                st.sessions.insert(key.clone(), ActiveSession { target: server.clone(), tx });
                Ok((port, rx))
            }
        }
    };
    let (port, rx) = match admitted {
        Ok(admitted) => admitted,
        Err(reason) => {
            tracing::info!("webrtc offer refused: {reason}");
            send_bye(identity, from, session, reason);
            return;
        }
    };
    tracing::info!("webrtc offer accepted for a listed server");
    let identity = identity.clone();
    let peer = from.to_string();
    let session = session.to_string();
    let console_server_id = server_id_for(&server);
    let listing = server.clone();
    tokio::spawn(async move {
        let reason = run_session(&identity, &peer, &session, &listing, port, rx).await;
        tracing::info!("webrtc session ended: {reason}");
        // Tell the player why setup failed instead of leaving them to time out.
        let bye_reason = match reason.as_str() {
            REASON_DIRECT_FAILED => Some(REASON_DIRECT_FAILED),
            "setup timed out" => Some("setup_timeout"),
            _ if reason.starts_with("failed:") => Some("host_error"),
            _ => None,
        };
        if let Some(bye_reason) = bye_reason {
            if bye_reason == REASON_DIRECT_FAILED || bye_reason == "setup_timeout" {
                console_log(
                    &console_server_id,
                    &format!("[Community] Direct connection failed ({bye_reason}); voice attaches if the direct path still opens."),
                );
            }
            send_bye(&identity, &peer, &session, bye_reason);
        }
        state().sessions.remove(&key);
    });
}

/// Routes one relay-stream message to its running stream task, if any.
fn route_stream(key: &str, message: &Value) -> bool {
    match state().streams.get(key) {
        Some(tx) => {
            let _ = tx.send(message.clone());
            true
        }
        None => false,
    }
}

/// Starts a relay-stream session: the Minecraft byte stream chunked over the
/// relays. This is the fallback transport for when no direct WebRTC path
/// exists between the two networks; it relies only on the relays being
/// reachable, which discovery already proves.
fn accept_stream(identity: &Arc<Identity>, from: &str, session: &str, key: String, signal: Signal) {
    let server = signal.value["server"].as_str().unwrap_or_default().to_string();
    let admitted = {
        let mut st = state();
        if st.streams.contains_key(&key) {
            return;
        }
        match admit(&mut st, from, &server, false) {
            Err(reason) => Err(reason),
            Ok(port) => {
                if st.streams.len() >= MAX_STREAMS {
                    Err("busy")
                } else {
                    let (tx, rx) = mpsc::unbounded_channel();
                    st.streams.insert(key.clone(), tx);
                    Ok((port, rx))
                }
            }
        }
    };
    let (port, mut rx) = match admitted {
        Ok(admitted) => admitted,
        Err(reason) => {
            tracing::info!("webrtc stream refused: {reason}");
            send_bye(identity, from, session, reason);
            return;
        }
    };
    tracing::info!("webrtc stream accepted for a listed server");
    console_log(
        &server_id_for(&server),
        "[Community] Player connected via relay fallback (direct path unavailable).",
    );
    let identity = identity.clone();
    let peer = from.to_string();
    let session = session.to_string();
    tokio::spawn(async move {
        let result = run_stream(&identity, &peer, &session, port, &mut rx).await;
        state().streams.remove(&key);
        tracing::info!("webrtc stream ended: {result}");
    });
}

/// Answers an e4mc-relay request: starts (or reuses) the tunnel for the
/// named server and hands the assigned domain to this player only, over the
/// same encrypted channel as every other signal. The domain is a capability
/// (anyone holding it can try to join; the game still authenticates), so it
/// is never broadcast and never logged. Admission uses the same limits as
/// offers and streams.
fn accept_e4mc(identity: &Arc<Identity>, from: &str, session: &str, signal: Signal) {
    if !crate::e4mc::enabled() {
        send_bye(identity, from, session, "e4mc_unavailable");
        return;
    }
    let server = signal.value["server"].as_str().unwrap_or_default().to_string();
    {
        let mut st = state();
        if let Err(reason) = admit(&mut st, from, &server, false) {
            tracing::info!("e4mc request refused: {reason}");
            send_bye(identity, from, session, reason);
            return;
        }
    }
    let identity = identity.clone();
    let peer = from.to_string();
    let session = session.to_string();
    let listing = server;
    tokio::spawn(async move {
        let lookup_listing = listing.clone();
        let lookup: crate::e4mc::PortLookup = Arc::new(move || {
            state()
                .targets
                .get(&lookup_listing)
                .map(|(port, _)| *port)
        });
        let server_id = server_id_for(&listing);
        let log: crate::e4mc::LogSink = Arc::new(move |line: &str| console_log(&server_id, line));
        let voice_port: u16 = std::env::var("AETHER_VOICE_PORT")
            .ok()
            .and_then(|value| value.trim().parse().ok())
            .filter(|port| *port > 0)
            .unwrap_or(DEFAULT_VOICE_PORT);
        match crate::e4mc::domain_for(&listing, lookup, log, voice_port).await {
            Some(domain) => {
                let _ = publish(
                    &identity,
                    &peer,
                    &json!({
                        "v": 1, "type": "e4mc_domain", "from": identity.pubkey, "to": peer,
                        "session": session, "name": domain,
                    }),
                );
                console_log(
                    &server_id_for(&listing),
                    "[Community] Player connected via e4mc relay (direct path unavailable).",
                );
            }
            None => send_bye(&identity, &peer, &session, "e4mc_unavailable"),
        }
    });
}

/// Frames waiting to be written to the local server, in sequence order.
struct ReorderBuffer {
    next: u64,
    pending: std::collections::BTreeMap<u64, Vec<u8>>,
}

impl ReorderBuffer {
    fn new() -> Self {
        Self { next: 0, pending: std::collections::BTreeMap::new() }
    }

    /// Buffers one frame and returns every frame that is now contiguous.
    /// Duplicates are dropped; far-future frames beyond the cap are dropped
    /// too (the sender retransmits), but the next expected frame always fits.
    fn push(&mut self, seq: u64, bytes: Vec<u8>) -> Vec<Vec<u8>> {
        if seq < self.next || (seq > self.next && self.pending.len() >= 256) {
            return Vec::new();
        }
        self.pending.entry(seq).or_insert(bytes);
        let mut ready = Vec::new();
        while let Some(bytes) = self.pending.remove(&self.next) {
            self.next += 1;
            ready.push(bytes);
        }
        ready
    }
}

fn publish_data(identity: &Arc<Identity>, peer: &str, session: &str, seq: u64, bytes: &[u8]) {
    let _ = publish(
        identity,
        peer,
        &json!({
            "v": 1, "type": "data", "from": identity.pubkey, "to": peer,
            "session": session, "seq": seq, "b64": BASE64_STANDARD.encode(bytes),
        }),
    );
}

fn publish_ack(identity: &Arc<Identity>, peer: &str, session: &str, ack: u64) {
    let _ = publish(
        identity,
        peer,
        &json!({
            "v": 1, "type": "ack", "from": identity.pubkey, "to": peer,
            "session": session, "seq": ack,
        }),
    );
}

/// Runs one relay-stream session until either side leaves.
async fn run_stream(
    identity: &Arc<Identity>,
    peer: &str,
    session: &str,
    port: u16,
    incoming: &mut mpsc::UnboundedReceiver<Value>,
) -> String {
    let tcp = match tokio::time::timeout(
        LOCAL_CONNECT_TIMEOUT,
        TcpStream::connect(("127.0.0.1", port)),
    )
    .await
    {
        Ok(Ok(stream)) => stream,
        _ => {
            send_bye(identity, peer, session, "server_unreachable");
            return "local connect failed".to_string();
        }
    };
    let _ = tcp.set_nodelay(true);
    let _ = publish(
        identity,
        peer,
        &json!({
            "v": 1, "type": "stream_ok", "from": identity.pubkey, "to": peer,
            "session": session,
        }),
    );
    let (mut tcp_read, mut tcp_write) = tcp.into_split();
    let (frame_tx, mut frame_rx) = mpsc::channel::<Vec<u8>>(STREAM_WINDOW);
    tokio::spawn(async move {
        let mut buf = vec![0u8; STREAM_CHUNK];
        loop {
            match tcp_read.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if frame_tx.send(buf[..n].to_vec()).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut next_seq: u64 = 0;
    let mut unacked: std::collections::VecDeque<(u64, Vec<u8>, Instant)> =
        std::collections::VecDeque::new();
    let mut reorder = ReorderBuffer::new();
    let mut last_activity = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    loop {
        tokio::select! {
            Some(bytes) = frame_rx.recv(), if unacked.len() < STREAM_WINDOW => {
                let seq = next_seq;
                next_seq += 1;
                publish_data(identity, peer, session, seq, &bytes);
                unacked.push_back((seq, bytes, Instant::now()));
                last_activity = Instant::now();
            }
            Some(message) = incoming.recv() => {
                last_activity = Instant::now();
                match message["type"].as_str() {
                    Some("data") => {
                        let decoded = message["seq"].as_u64().and_then(|seq| {
                            message["b64"]
                                .as_str()
                                .and_then(|text| BASE64_STANDARD.decode(text).ok())
                                .filter(|bytes| bytes.len() <= STREAM_CHUNK * 2)
                                .map(|bytes| (seq, bytes))
                        });
                        if let Some((seq, bytes)) = decoded {
                            for chunk in reorder.push(seq, bytes) {
                                if tcp_write.write_all(&chunk).await.is_err() {
                                    return "local write failed".to_string();
                                }
                            }
                            if reorder.next > 0 {
                                publish_ack(identity, peer, session, reorder.next - 1);
                            }
                        }
                    }
                    Some("ack") => {
                        if let Some(ack) = message["seq"].as_u64() {
                            while unacked.front().is_some_and(|(seq, _, _)| *seq <= ack) {
                                unacked.pop_front();
                            }
                        }
                    }
                    Some("bye") => return "player left".to_string(),
                    _ => {}
                }
            }
            _ = tick.tick() => {
                // The server closed its side and everything was delivered.
                if frame_rx.is_closed() && unacked.is_empty() {
                    send_bye(identity, peer, session, "stream_closed");
                    return "server closed".to_string();
                }
                let now = Instant::now();
                for (seq, bytes, sent) in unacked.iter_mut() {
                    if now.duration_since(*sent) >= STREAM_RETRANSMIT {
                        publish_data(identity, peer, session, *seq, bytes);
                        *sent = now;
                    }
                }
                if now.duration_since(last_activity) > IDLE_TIMEOUT {
                    return "idle timeout".to_string();
                }
            }
        }
    }
}

fn deliver(key: &str, signal: Signal) {
    let mut st = state();
    if let Some(active) = st.sessions.get(key) {
        let _ = active.tx.send(signal);
        return;
    }
    // Only candidates can arrive before their offer. Anything else is dropped.
    if signal.kind != "candidate" {
        return;
    }
    if !st.pending.contains_key(key) && st.pending.len() >= MAX_PENDING_KEYS {
        st.pending.clear();
    }
    let list = st.pending.entry(key.to_string()).or_default();
    if list.len() < MAX_PENDING_CANDIDATES {
        list.push(signal);
    }
}

fn send_bye(identity: &Identity, to: &str, session: &str, reason: &str) {
    let message = json!({
        "v": 1, "type": "bye", "from": identity.pubkey, "to": to,
        "session": session, "reason": reason,
    });
    let _ = publish(identity, to, &message);
}

/// Sends one NIP-44 direct event to `peer` through every relay.
fn publish(identity: &Identity, peer: &str, message: &Value) -> Result<()> {
    let topic = self_topic(peer);
    let kind = nostr_publish::kind_for_topic(&topic);
    let key = nip44::conversation_key(&identity.secret_bytes(), peer)?;
    let content = nip44::encrypt(&message.to_string(), &key)?;
    let tags = json!([["x", topic], ["p", peer]]);
    // Signaling carries proof of work (18 bits, matching the client):
    // relays silently drop un-PoW'd writes from unknown keys, which left
    // offers and ICE candidates unanswered in the field.
    let event = nostr_publish::sign_event_pow(identity, now_secs(), kind, &tags, &content, 18)?;
    tracing::debug!("webrtc publishing {}", message["type"].as_str().unwrap_or("?"));
    // With no relay connected the event is dropped; the player's offer times out and can be retried.
    let _ = outbox().send(json!(["EVENT", event]).to_string());
    Ok(())
}

/// Counts one finished direction. The second one ends the session.
fn finish_half(finished: &AtomicUsize, end: &mpsc::UnboundedSender<String>) {
    if finished.fetch_add(1, Ordering::SeqCst) == 1 {
        let _ = end.send("both directions finished".to_string());
    }
}

fn touch(activity: &Activity) {
    *activity.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Instant::now();
}

fn idle_for(activity: &Activity) -> Duration {
    activity
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .elapsed()
}

/// STUN URLs from `AETHER_STUN_URLS` (comma separated). Unset means the defaults;
/// an empty value or `none` disables STUN, which is what CI uses.
fn stun_urls() -> Vec<String> {
    let raw = std::env::var("AETHER_STUN_URLS").unwrap_or_else(|_| DEFAULT_STUN_URLS.to_string());
    let raw = raw.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    raw.split(',')
        .map(str::trim)
        .filter(|url| url.starts_with("stun:") || url.starts_with("stuns:"))
        .take(4)
        .map(str::to_string)
        .collect()
}

/// TURN servers from the environment: `AETHER_TURN_URL` with
/// `AETHER_TURN_USERNAME`/`AETHER_TURN_PASSWORD` configures a relay; `none`
/// (or nothing configured) means no relay at all. A custom URL without
/// credentials is ignored with a warning, never half-configured.
fn turn_servers() -> Vec<RTCIceServer> {
    turn_servers_from(
        std::env::var("AETHER_TURN_URL").ok(),
        std::env::var("AETHER_TURN_USERNAME").ok(),
        std::env::var("AETHER_TURN_PASSWORD").ok(),
    )
}

/// One TURN server entry. The credential-type enum is not nameable outside
/// the webrtc crate, and its default ("Unspecified") makes peer creation
/// reject TURN servers outright, so the Password type is spelled via serde.
fn turn_entry(url: String, username: String, credential: String) -> RTCIceServer {
    serde_json::from_value(serde_json::json!({
        "urls": [url],
        "username": username,
        "credential": credential,
        "credential_type": "Password",
    }))
    .unwrap_or_default()
}

fn turn_servers_from(
    url: Option<String>,
    username: Option<String>,
    password: Option<String>,
) -> Vec<RTCIceServer> {
    let clean = |value: Option<String>| {
        value.map(|value| value.trim().to_string()).filter(|value| !value.is_empty())
    };
    let (url, username, password) = (clean(url), clean(username), clean(password));
    if url.as_deref().is_some_and(|value| value.eq_ignore_ascii_case("none")) {
        return Vec::new();
    }
    match (url, username, password) {
        (None, None, None) => Vec::new(),
        (Some(url), Some(username), Some(password)) => vec![turn_entry(url, username, password)],
        _ => {
            tracing::warn!(
                "webrtc TURN ignored: AETHER_TURN_URL needs AETHER_TURN_USERNAME and AETHER_TURN_PASSWORD"
            );
            Vec::new()
        }
    }
}

/// The candidate type (`host`, `srflx`, `prflx`, `relay`). The address is never logged.
fn candidate_type(candidate: &str) -> &str {
    candidate.split_whitespace().skip_while(|token| *token != "typ").nth(1).unwrap_or("unknown")
}

/// Runs one WebRTC session until either side leaves. Returns the reason it ended.
async fn run_session(
    identity: &Arc<Identity>,
    peer: &str,
    session: &str,
    listing: &str,
    port: u16,
    mut signals: mpsc::UnboundedReceiver<Signal>,
) -> String {
    let tasks: Tasks = Arc::new(Mutex::new(Vec::new()));
    let result = session_body(identity, peer, session, listing, port, &mut signals, &tasks).await;
    for task in tasks.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).drain(..) {
        task.abort();
    }
    match result {
        Ok(reason) => reason,
        Err(err) => format!("failed: {err:#}"),
    }
}

async fn session_body(
    identity: &Arc<Identity>,
    peer: &str,
    session: &str,
    listing: &str,
    port: u16,
    signals: &mut mpsc::UnboundedReceiver<Signal>,
    tasks: &Tasks,
) -> Result<String> {
    let mut configuration = RTCConfiguration::default();
    let urls = stun_urls();
    tracing::info!("webrtc STUN servers: {}", urls.len());
    if !urls.is_empty() {
        configuration.ice_servers.push(RTCIceServer { urls, ..Default::default() });
    }
    let turns = turn_servers();
    if !turns.is_empty() {
        tracing::info!("webrtc TURN servers: {}", turns.len());
        configuration.ice_servers.extend(turns);
    }
    let pc = Arc::new(api().new_peer_connection(configuration).await?);
    let outcome = drive(&pc, identity, peer, session, listing, port, signals, tasks).await;
    let _ = pc.close().await;
    outcome
}

async fn drive(
    pc: &Arc<webrtc::peer_connection::RTCPeerConnection>,
    identity: &Arc<Identity>,
    peer: &str,
    session: &str,
    listing: &str,
    port: u16,
    signals: &mut mpsc::UnboundedReceiver<Signal>,
    tasks: &Tasks,
) -> Result<String> {
    let activity: Activity = Arc::new(Mutex::new(Instant::now()));
    let (end_tx, mut end_rx) = mpsc::unbounded_channel::<String>();
    let (ice_tx, mut ice_rx) = mpsc::unbounded_channel::<RTCIceCandidateInit>();
    pc.on_ice_candidate(Box::new(move |candidate: Option<RTCIceCandidate>| {
        let tx = ice_tx.clone();
        Box::pin(async move {
            if let Some(candidate) = candidate {
                if let Ok(init) = candidate.to_json() {
                    tracing::info!("webrtc local candidate: {}", candidate_type(&init.candidate));
                    let _ = tx.send(init);
                }
            } else {
                tracing::info!("webrtc local candidates gathered");
            }
        })
    }));

    pc.on_ice_connection_state_change(Box::new(move |state: RTCIceConnectionState| {
        tracing::info!("webrtc ICE {state}");
        if matches!(state, RTCIceConnectionState::Failed) {
            tracing::warn!("webrtc ICE failed: no direct path between the two networks");
        }
        Box::pin(async {})
    }));

    let (state_tx, mut state_rx) = mpsc::unbounded_channel::<RTCPeerConnectionState>();
    pc.on_peer_connection_state_change(Box::new(move |state: RTCPeerConnectionState| {
        let tx = state_tx.clone();
        Box::pin(async move {
            let _ = tx.send(state);
        })
    }));

    let bridge_end = end_tx.clone();
    let bridge_activity = activity.clone();
    let bridge_tasks = tasks.clone();
    let bridge_listing = listing.to_string();
    pc.on_data_channel(Box::new(move |channel: Arc<RTCDataChannel>| {
        let end = bridge_end.clone();
        let activity = bridge_activity.clone();
        let tasks = bridge_tasks.clone();
        let listing = bridge_listing.clone();
        Box::pin(async move {
            if channel.label() == VOICE_CHANNEL_LABEL {
                open_voice(channel, activity, tasks, &listing).await;
            } else {
                open_bridge(channel, &listing, port, end, activity, tasks).await;
            }
        })
    }));

    let offer = signals.recv().await.context("no offer")?;
    let offer_sdp = offer.value["sdp"].as_str().context("offer without sdp")?.to_string();
    pc.set_remote_description(RTCSessionDescription::offer(offer_sdp)?).await?;
    let answer = pc.create_answer(None).await?;
    pc.set_local_description(answer.clone()).await?;
    publish(
        identity,
        peer,
        &json!({
            "v": 1, "type": "answer", "from": identity.pubkey, "to": peer,
            "session": session, "sdpType": "answer", "sdp": answer.sdp,
        }),
    )?;

    let mut connected = false;
    let mut disconnected_since: Option<Instant> = None;
    let started = Instant::now();
    let mut watch = tokio::time::interval(WATCH_INTERVAL);
    let mut host_candidates = 0usize;
    let mut srflx_candidates = 0usize;
    let mut relay_candidates = 0usize;
    let reason = loop {
        tokio::select! {
            Some(first) = ice_rx.recv() => {
                // Batch the burst: ONE event with every candidate instead of
                // one event per candidate. Per-candidate publishes flooded
                // relays into rate-limit bans in the field, after which no
                // signaling got through at all.
                let mut batch = vec![first];
                let deadline = Instant::now() + Duration::from_millis(300);
                while batch.len() < 32 {
                    let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                        break;
                    };
                    match tokio::time::timeout(remaining, ice_rx.recv()).await {
                        Ok(Some(next)) => batch.push(next),
                        _ => break,
                    }
                }
                let mut candidates = Vec::with_capacity(batch.len());
                for init in batch {
                    match candidate_type(&init.candidate) {
                        "host" => host_candidates += 1,
                        "srflx" => srflx_candidates += 1,
                        "relay" => relay_candidates += 1,
                        _ => {}
                    }
                    let mut entry = json!({ "candidate": init.candidate });
                    if let Some(mid) = &init.sdp_mid {
                        entry["sdpMid"] = json!(mid);
                    }
                    if let Some(index) = init.sdp_mline_index {
                        entry["sdpMLineIndex"] = json!(index);
                    }
                    candidates.push(entry);
                }
                let _ = publish(identity, peer, &json!({
                    "v": 1, "type": "candidates", "from": identity.pubkey, "to": peer,
                    "session": session, "candidates": candidates,
                }));
            }
            Some(signal) = signals.recv() => match signal.kind.as_str() {
                "candidate" => {
                    if let Some(candidate) = signal.value["candidate"].as_str() {
                        tracing::info!("webrtc remote candidate: {}", candidate_type(candidate));
                        let init = RTCIceCandidateInit {
                            candidate: candidate.to_string(),
                            sdp_mid: signal.value["sdpMid"].as_str().map(str::to_string),
                            sdp_mline_index: signal.value["sdpMLineIndex"].as_u64().map(|i| i as u16),
                            username_fragment: None,
                        };
                        if pc.add_ice_candidate(init).await.is_err() {
                            tracing::warn!("webrtc remote candidate rejected");
                        }
                    }
                }
                "candidates" => {
                    if let Some(entries) = signal.value["candidates"].as_array() {
                        for entry in entries {
                            let Some(candidate) = entry["candidate"].as_str() else {
                                continue;
                            };
                            tracing::info!("webrtc remote candidate: {}", candidate_type(candidate));
                            let init = RTCIceCandidateInit {
                                candidate: candidate.to_string(),
                                sdp_mid: entry["sdpMid"].as_str().map(str::to_string),
                                sdp_mline_index: entry["sdpMLineIndex"].as_u64().map(|i| i as u16),
                                username_fragment: None,
                            };
                            if pc.add_ice_candidate(init).await.is_err() {
                                tracing::warn!("webrtc remote candidate rejected");
                            }
                        }
                    }
                }
                "bye" => break "player left".to_string(),
                _ => {}
            },
            Some(state) = state_rx.recv() => match state {
                RTCPeerConnectionState::Connected => {
                    connected = true;
                    disconnected_since = None;
                }
                RTCPeerConnectionState::Failed => break REASON_DIRECT_FAILED.to_string(),
                RTCPeerConnectionState::Closed => break format!("connection {state}"),
                // Disconnected is transient (consent freshness can recover);
                // the watch tick ends the session only if it lasts.
                RTCPeerConnectionState::Disconnected => {
                    if disconnected_since.is_none() {
                        disconnected_since = Some(Instant::now());
                    }
                }
                _ => {}
            },
            Some(reason) = end_rx.recv() => break reason,
            _ = watch.tick() => {
                if !connected && started.elapsed() > SETUP_TIMEOUT {
                    break "setup timed out".to_string();
                }
                if let Some(since) = disconnected_since {
                    if since.elapsed() > DISCONNECTED_GRACE {
                        break "connection disconnected".to_string();
                    }
                }
                if connected && idle_for(&activity) > IDLE_TIMEOUT {
                    break "idle timeout".to_string();
                }
            }
        }
    };
    if reason == REASON_DIRECT_FAILED
        || reason == "setup timed out"
        || reason == "connection disconnected"
        || reason.starts_with("failed:")
    {
        console_log(
            &server_id_for(listing),
            &format!(
                "[Community] ICE candidates gathered: host={host_candidates}, srflx={srflx_candidates}, relay={relay_candidates}; no working path between the networks."
            ),
        );
    }
    Ok(reason)
}

fn voice_port() -> u16 {
    voice_port_from(std::env::var("AETHER_VOICE_PORT").ok())
}

fn voice_port_from(raw: Option<String>) -> u16 {
    raw.and_then(|value| value.trim().parse::<u16>().ok())
        .filter(|port| *port >= 1)
        .unwrap_or(DEFAULT_VOICE_PORT)
}

/// Forwards one voice data channel to a local UDP socket (the voice server
/// next to the game server). Datagrams travel opaquely in both directions;
/// the voice handshake runs end to end between the game client and the
/// server. Tasks register in `tasks` so they end with the session.
async fn open_voice(channel: Arc<RTCDataChannel>, activity: Activity, tasks: Tasks, listing: &str) {
    let port = voice_port();
    // Register the handler BEFORE the socket bind, exactly like the game
    // bridge: webrtc-rs discards messages that arrive with no handler set.
    // Voice is loss-tolerant by design (and the guest creates the channel
    // without retransmits), so the queue drops on full (try_send) instead
    // of stalling fresh audio behind a full buffer.
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(64);
    channel.on_message(Box::new(move |message: DataChannelMessage| {
        let tx = tx.clone();
        Box::pin(async move {
            let _ = tx.try_send(message.data.to_vec());
        })
    }));
    let socket = match UdpSocket::bind("127.0.0.1:0").await {
        Ok(socket) => Arc::new(socket),
        Err(_) => return,
    };
    tracing::info!("webrtc voice channel open, forwarding UDP to 127.0.0.1:{port}");
    console_log(
        &server_id_for(listing),
        "[Community] Voice channel open (forwarding voice UDP to the game server).",
    );
    let to_server = socket.clone();
    let to_server_activity = activity.clone();
    let to_server_task = tokio::spawn(async move {
        while let Some(bytes) = rx.recv().await {
            if bytes.len() <= MAX_VOICE_PACKET {
                let _ = to_server.send_to(&bytes, ("127.0.0.1", port)).await;
                touch(&to_server_activity);
            }
        }
    });
    tasks.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(to_server_task);
    let from_server = socket.clone();
    let from_server_activity = activity;
    let replies = channel.clone();
    let from_server_task = tokio::spawn(async move {
        let mut buffer = vec![0u8; MAX_VOICE_PACKET];
        loop {
            match from_server.recv_from(&mut buffer).await {
                Ok((count, _)) => {
                    touch(&from_server_activity);
                    let _ = replies.send(&Bytes::copy_from_slice(&buffer[..count])).await;
                }
                Err(_) => break,
            }
        }
    });
    tasks.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(from_server_task);
}

/// Connects the data channel to the local Minecraft port and moves frames both ways.
/// Logs the per-session byte totals once both directions have finished,
/// whichever path each task took to get there (Drop runs on every exit).
struct SessionTotalsGuard {
    totals: Arc<(AtomicU64, AtomicU64, AtomicUsize)>,
    console_id: String,
}

impl Drop for SessionTotalsGuard {
    fn drop(&mut self) {
        if self.totals.2.fetch_add(1, Ordering::SeqCst) == 1 {
            let from_player = self.totals.0.load(Ordering::SeqCst);
            let to_player = self.totals.1.load(Ordering::SeqCst);
            if from_player > 0 || to_player > 0 {
                console_log(
                    &self.console_id,
                    &format!(
                        "[Community] Session totals: received {from_player} bytes from the player, forwarded {to_player} bytes to the player."
                    ),
                );
            }
        }
    }
}

async fn open_bridge(
    channel: Arc<RTCDataChannel>,
    listing: &str,
    port: u16,
    end: mpsc::UnboundedSender<String>,
    activity: Activity,
    tasks: Tasks,
) {
    if channel.label() != CHANNEL_LABEL {
        let _ = end.send("unexpected data channel".to_string());
        return;
    }
    // The message handler MUST be registered before anything else here.
    // webrtc-rs drops data-channel messages that arrive while no handler is
    // set (its do_message simply discards them), and the player starts
    // sending the moment the channel opens — on a loaded Windows host the
    // local TCP connect below routinely took longer than that, so the
    // player's handshake was silently discarded and the login timed out
    // after 30 s, every time. Registering first queues the early frames in
    // the bounded channel until the writer task below starts.
    let (inbound_tx, mut inbound_rx) = mpsc::channel::<Vec<u8>>(CHANNEL_QUEUE);
    channel.on_message(Box::new(move |message: DataChannelMessage| {
        let tx = inbound_tx.clone();
        Box::pin(async move {
            let _ = tx.send(message.data.to_vec()).await;
        })
    }));
    let tcp = match tokio::time::timeout(LOCAL_CONNECT_TIMEOUT, TcpStream::connect(("127.0.0.1", port))).await {
        Ok(Ok(tcp)) => tcp,
        _ => {
            // Visible in the panel console: this is the difference between
            // "the network failed" and "the Minecraft server is not actually
            // accepting connections right now" (still starting, crashed...).
            console_log(
                &server_id_for(listing),
                &format!("[Community] Direct connection failed: the local Minecraft server did not accept the connection on port {port}. Is the server fully started?"),
            );
            let _ = channel.send(&Bytes::from_static(&[KIND_CLOSE])).await;
            let _ = end.send("the local server did not accept the connection".to_string());
            return;
        }
    };
    let _ = tcp.set_nodelay(true);
    console_log(
        &server_id_for(listing),
        "[Community] Player connected via direct WebRTC.",
    );
    tracing::debug!("webrtc data channel open, local server connected");
    let (mut reader, mut writer) = tcp.into_split();

    // Each direction counts once it has finished. The session ends when both have.
    let finished = Arc::new(AtomicUsize::new(0));
    // (received from player, forwarded to player, directions finished)
    let totals: Arc<(AtomicU64, AtomicU64, AtomicUsize)> =
        Arc::new((AtomicU64::new(0), AtomicU64::new(0), AtomicUsize::new(0)));

    let inbound_end = end.clone();
    let inbound_activity = activity.clone();
    let inbound_finished = finished.clone();
    let inbound_console_id = server_id_for(listing);
    let inbound_first = Arc::new(AtomicBool::new(true));
    let inbound_totals = totals.clone();
    let inbound_guard = SessionTotalsGuard {
        totals: totals.clone(),
        console_id: inbound_console_id.clone(),
    };
    let inbound = tokio::spawn(async move {
        let _totals_guard = inbound_guard;
        loop {
            let Some(frame) = inbound_rx.recv().await else {
                let _ = inbound_end.send("data channel closed".to_string());
                return;
            };
            touch(&inbound_activity);
            if frame.len() > MAX_FRAME_BYTES {
                let _ = inbound_end.send("oversized frame".to_string());
                return;
            }
            let Some((&kind, payload)) = frame.split_first() else {
                continue;
            };
            match kind {
                KIND_DATA => {
                    if !payload.is_empty()
                        && inbound_first.swap(false, Ordering::SeqCst)
                    {
                        console_log(
                            &inbound_console_id,
                            "[Community] Receiving game data from the player.",
                        );
                    }
                    inbound_totals.0.fetch_add(payload.len() as u64, Ordering::SeqCst);
                    if writer.write_all(payload).await.is_err() {
                        let _ = inbound_end.send("the local server closed the connection".to_string());
                        return;
                    }
                }
                KIND_EOF => {
                    // The player finished sending. Half-close toward the server and keep the
                    // server-to-player direction going until it finishes too.
                    let _ = writer.shutdown().await;
                    finish_half(&inbound_finished, &inbound_end);
                    return;
                }
                KIND_CLOSE => {
                    let _ = inbound_end.send("player left".to_string());
                    return;
                }
                _ => {}
            }
        }
    });

    let outbound_end = end.clone();
    let outbound_activity = activity.clone();
    let outbound_channel = channel.clone();
    let outbound_finished = finished.clone();
    let outbound_console_id = server_id_for(listing);
    let outbound_first = Arc::new(AtomicBool::new(true));
    let outbound_totals = totals.clone();
    let outbound_guard = SessionTotalsGuard {
        totals: totals.clone(),
        console_id: outbound_console_id.clone(),
    };
    let outbound = tokio::spawn(async move {
        let _totals_guard = outbound_guard;
        let mut buffer = vec![0u8; TCP_CHUNK_BYTES + 1];
        loop {
            let read = match reader.read(&mut buffer[1..]).await {
                Ok(read) => read,
                Err(_) => {
                    let _ = outbound_end.send("the local server read failed".to_string());
                    return;
                }
            };
            if read == 0 {
                // The server finished. Tell the player with EOF (not CLOSE), so frames still
                // in flight are delivered before the socket closes on their side.
                if outbound_channel.send(&Bytes::from_static(&[KIND_EOF])).await.is_err() {
                    let _ = outbound_end.send("the data channel failed".to_string());
                    return;
                }
                finish_half(&outbound_finished, &outbound_end);
                return;
            }
            buffer[0] = KIND_DATA;
            if outbound_first.swap(false, Ordering::SeqCst) {
                console_log(
                    &outbound_console_id,
                    "[Community] Forwarding server data to the player.",
                );
            }
            touch(&outbound_activity);
            if outbound_channel
                .send(&Bytes::copy_from_slice(&buffer[..read + 1]))
                .await
                .is_err()
            {
                let _ = outbound_end.send("the data channel failed".to_string());
                return;
            }
            outbound_totals.1.fetch_add(read as u64, Ordering::SeqCst);
        }
    });

    let mut handles = tasks.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    handles.push(inbound);
    handles.push(outbound);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with_target(session: &str) -> State {
        let mut st = State::default();
        st.targets.insert(session.to_string(), (25565, String::new()));
        st
    }

    #[test]
    fn refuses_servers_that_are_not_listed() {
        let mut st = State::default();
        assert_eq!(admit(&mut st, &"a".repeat(64), "missing", true), Err("not_listed"));
    }

    #[test]
    fn admits_a_listed_server_and_counts_offers_per_sender() {
        let mut st = state_with_target("survival");
        let sender = "b".repeat(64);
        for _ in 0..MAX_OFFERS_PER_MINUTE {
            assert_eq!(admit(&mut st, &sender, "survival", true), Ok(25565));
        }
        assert_eq!(admit(&mut st, &sender, "survival", true), Err("rate_limited"));
        // Fallback legs (e4mc / relay stream) do not consume the offer budget:
        // they are continuations of an already-admitted join.
        assert_eq!(admit(&mut st, &sender, "survival", false), Ok(25565));
    }

    #[test]
    fn limits_sessions_per_server() {
        let mut st = state_with_target("survival");
        let (tx, _rx) = mpsc::unbounded_channel();
        for index in 0..MAX_SESSIONS_PER_SERVER {
            st.sessions.insert(
                format!("peer{index}/s"),
                ActiveSession { target: "survival".to_string(), tx: tx.clone() },
            );
        }
        assert_eq!(admit(&mut st, &"c".repeat(64), "survival", true), Err("busy"));
    }

    #[test]
    fn turn_is_off_unless_configured() {
        // No default relay: direct pairs and the e4mc tunnel carry joins;
        // a TURN server is only used when the operator configures one.
        assert!(turn_servers_from(None, None, None).is_empty());
    }

    #[test]
    fn turn_can_be_disabled_or_customized() {
        assert!(turn_servers_from(Some("none".to_string()), None, None).is_empty());
        let custom = turn_servers_from(
            Some("turn:example.com:3478".to_string()),
            Some("u".to_string()),
            Some("p".to_string()),
        );
        assert_eq!(custom.len(), 1);
        assert_eq!(custom[0].urls, vec!["turn:example.com:3478".to_string()]);
        assert_eq!(custom[0].credential, "p");
        // A custom URL without credentials is ignored, not half-configured.
        assert!(turn_servers_from(Some("turn:example.com:3478".to_string()), None, None).is_empty());
    }

    #[test]
    fn voice_port_defaults_and_validates() {
        assert_eq!(voice_port_from(None), DEFAULT_VOICE_PORT);
        assert_eq!(voice_port_from(Some("24555".to_string())), 24555);
        assert_eq!(voice_port_from(Some("0".to_string())), DEFAULT_VOICE_PORT);
        assert_eq!(voice_port_from(Some("99999".to_string())), DEFAULT_VOICE_PORT);
        assert_eq!(voice_port_from(Some("abc".to_string())), DEFAULT_VOICE_PORT);
    }

    #[test]
    fn reorder_buffer_delivers_in_order_once() {
        let mut buffer = ReorderBuffer::new();
        assert!(buffer.push(1, vec![1]).is_empty());
        assert_eq!(buffer.push(0, vec![0]), vec![vec![0], vec![1]]);
        // Duplicates and already-delivered frames are dropped.
        assert!(buffer.push(1, vec![9]).is_empty());
        assert!(buffer.push(0, vec![9]).is_empty());
        assert_eq!(buffer.push(2, vec![2]), vec![vec![2]]);
    }

    #[test]
    fn self_topic_has_no_padding() {
        let topic = self_topic(&"d".repeat(64));
        assert!(!topic.contains('='));
        assert_eq!(topic.len(), 43);
    }
}
