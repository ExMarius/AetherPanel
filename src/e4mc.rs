//! e4mc relay fallback: share a listed server through the public e4mc relay.
//!
//! When no direct WebRTC path exists between the host and a player, the host
//! can still be reached through the volunteer-run e4mc relay network instead
//! of the slow Nostr-relay byte stream: the panel opens one outbound QUIC
//! connection to an e4mc relay (ALPN `quiclime`), the relay assigns a
//! subdomain, and every visiting player connection arrives as one QUIC stream
//! that this module bridges byte-for-byte to the local Minecraft server.
//!
//! The player side never touches this directly: the panel hands the assigned
//! domain to the requesting player over the existing NIP-44-encrypted
//! signaling, and the player's mod rewrites its handshake to that domain and
//! connects to the relay's public TCP port. The relay routes by the handshake
//! address, so it never needs to know who anyone is; the Minecraft traffic
//! itself stays encrypted by the game (online-mode) exactly as with a direct
//! join, and the relay only forwards bytes.
//!
//! The assigned domain is a capability: anyone who learns it can try to
//! connect (the game's own online-mode authentication and whitelist still
//! apply). It is therefore only ever sent to a player who asked for a listed
//! server over the encrypted channel, and it is never logged.
//!
//! One tunnel runs per listed server, started on the first player request
//! and kept alive with reconnect backoff until the panel exits. The tunnel
//! only forwards when the server is currently listed (the port lookup fails
//! closed). `AETHER_E4MC=off` disables the feature entirely.
//!
//! The wire protocol (broker lookup, control stream messages, one stream per
//! guest) follows the public e4mc/quiclime protocol as implemented by the
//! official mod and by independent clients such as e4mc-external (MIT).

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use quinn::{ClientConfig, Connection, Endpoint, RecvStream, SendStream, TransportConfig};
use rustls_platform_verifier::BuilderVerifierExt;
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::Notify,
    time::timeout,
};

/// Asks which relay to use. The broker answers with the least loaded relay.
const BROKER_URL: &str = "https://broker.e4mc.link/getBestRelay";
/// The ALPN both ends of the relay session speak.
const ALPN: &[u8] = b"quiclime";
const TIMEOUT: Duration = Duration::from_secs(15);
/// How long a player request may wait for a tunnel to come up.
const DOMAIN_WAIT: Duration = Duration::from_secs(20);
/// Simultaneous guest streams bridged through one tunnel.
const MAX_GUESTS: usize = 16;
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);
/// A session that lasted this long worked, so the next retry starts over.
const RETRY_RESET: Duration = Duration::from_secs(60);

/// Current local port of the shared server, or `None` while it is not listed.
pub type PortLookup = Arc<dyn Fn() -> Option<u16> + Send + Sync>;
/// Adds a line to the server's panel console (already server-scoped by the caller).
pub type LogSink = Arc<dyn Fn(&str) + Send + Sync>;

struct Tunnel {
    domain: Mutex<Option<String>>,
    notify: Notify,
    started: AtomicBool,
    guests: AtomicUsize,
}

static TUNNELS: OnceLock<Mutex<HashMap<String, Arc<Tunnel>>>> = OnceLock::new();

fn tunnels() -> &'static Mutex<HashMap<String, Arc<Tunnel>>> {
    TUNNELS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Whether the e4mc fallback is enabled (`AETHER_E4MC=off` turns it off).
pub fn enabled() -> bool {
    !matches!(
        std::env::var("AETHER_E4MC").as_deref(),
        Ok("off" | "none" | "0" | "false")
    )
}

/// The assigned relay domain for `listing`, starting the tunnel on first use.
///
/// Waits up to [`DOMAIN_WAIT`] for the tunnel to come up; returns `None` when
/// the feature is disabled or the relay could not be reached in time.
pub async fn domain_for(listing: &str, lookup: PortLookup, log: LogSink) -> Option<String> {
    if !enabled() {
        return None;
    }
    let tunnel = {
        let mut map = tunnels().lock().unwrap_or_else(|p| p.into_inner());
        map.entry(listing.to_string())
            .or_insert_with(|| {
                Arc::new(Tunnel {
                    domain: Mutex::new(None),
                    notify: Notify::new(),
                    started: AtomicBool::new(false),
                    guests: AtomicUsize::new(0),
                })
            })
            .clone()
    };
    if !tunnel.started.swap(true, Ordering::SeqCst) {
        let task_tunnel = tunnel.clone();
        tokio::spawn(async move {
            run_tunnel(task_tunnel, lookup, log).await;
        });
    }
    let deadline = Instant::now() + DOMAIN_WAIT;
    loop {
        if let Some(domain) = tunnel.domain.lock().unwrap_or_else(|p| p.into_inner()).clone() {
            return Some(domain);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        // Short slices instead of one long wait: a notify racing the domain
        // check above must not strand the waiter until the deadline.
        let wait = remaining.min(Duration::from_millis(250));
        let _ = timeout(wait, tunnel.notify.notified()).await;
    }
}

/// Keeps one relay session up: connect, serve guests, retry with backoff.
async fn run_tunnel(listing: String, tunnel: Arc<Tunnel>, lookup: PortLookup, log: LogSink) {
    let mut backoff = RETRY_FIRST;
    loop {
        let started = Instant::now();
        match session(&tunnel, &lookup, &log).await {
            Ok(()) => tracing::debug!("e4mc session for a listed server closed"),
            Err(error) => {
                tracing::debug!("e4mc session failed: {error:#}");
                if started.elapsed() >= RETRY_RESET {
                    backoff = RETRY_FIRST;
                }
            }
        }
        // The domain no longer answers once the session is down; clear it so
        // waiting players do not get a dead address.
        *tunnel.domain.lock().unwrap_or_else(|p| p.into_inner()) = None;
        tunnel.notify.notify_waiters();
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(RETRY_MAX);
        let _ = &listing;
    }
}

/// One relay attachment: broker lookup, QUIC connect, domain assignment, then
/// bridging guest streams until the connection dies.
async fn session(tunnel: &Arc<Tunnel>, lookup: &PortLookup, log: &LogSink) -> Result<()> {
    let (host, port) = ask_broker().await?;
    let (endpoint, conn) = connect(&host, port)
        .await
        .with_context(|| format!("could not reach the e4mc relay (is UDP blocked?)"))?;
    let _guard = CloseOnDrop(conn.clone());

    let (mut send, recv) = conn.open_bi().await?;
    send_message(&mut send, r#"{"kind":"request_domain_assignment"}"#).await?;
    let mut control = Control { recv, buf: Vec::new() };

    let domain = timeout(TIMEOUT, async {
        loop {
            let msg = control.next().await?;
            if msg["kind"] == "domain_assignment_complete" {
                return msg["domain"]
                    .as_str()
                    .map(str::to_string)
                    .context("relay sent no domain");
            }
        }
    })
    .await
    .context("relay did not assign an address")??;

    *tunnel.domain.lock().unwrap_or_else(|p| p.into_inner()) = Some(domain);
    tunnel.notify.notify_waiters();
    let line = "[Community] e4mc relay tunnel connected.";
    log(line);
    tracing::info!("e4mc relay tunnel connected");

    loop {
        tokio::select! {
            stream = conn.accept_bi() => {
                let (send, recv) = stream?;
                let lookup = lookup.clone();
                let log = log.clone();
                let tunnel = tunnel.clone();
                tokio::spawn(async move {
                    bridge(send, recv, lookup, log, tunnel).await;
                });
            }
            msg = control.next() => {
                let msg = msg?;
                if msg["kind"] == "request_message_broadcast" {
                    if let Some(text) = msg["message"].as_str() {
                        // Relay notices (maintenance, rate limits) are operator
                        // information; the text comes from the relay, not a player.
                        let line = format!("[Community] e4mc relay message: {text}");
                        log(&line);
                    }
                }
            }
        }
    }
}

/// Closes the QUIC connection cleanly when the session future is dropped.
struct CloseOnDrop(Connection);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.0.close(0u32.into(), b"closed by host");
    }
}

async fn ask_broker() -> Result<(String, u16)> {
    // Idempotent: the panel installs the ring provider at startup, but the
    // tunnel tasks must not depend on that having happened first.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::Client::builder()
        .timeout(TIMEOUT)
        .user_agent(concat!("aetherpanel-e4mc/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("could not build the broker client")?;
    let body = client
        .get(BROKER_URL)
        .header("Accept", "application/json")
        .send()
        .await
        .context("the e4mc broker is unreachable")?
        .error_for_status()
        .context("the e4mc broker refused the request")?
        .text()
        .await
        .context("reading the broker answer failed")?;
    let json: Value = serde_json::from_str(&body).context("broker sent invalid JSON")?;
    let host = json["host"].as_str().context("broker sent no host")?;
    let port = json["port"]
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .context("broker sent no port")?;
    Ok((host.to_string(), port))
}

async fn connect(host: &str, port: u16) -> Result<(Endpoint, Connection)> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_platform_verifier()?
        .with_no_client_auth();
    tls.alpn_protocols = vec![ALPN.to_vec()];

    let mut transport = TransportConfig::default();
    transport
        .max_concurrent_bidi_streams(512u32.into())
        .keep_alive_interval(Some(Duration::from_secs(5)))
        .max_idle_timeout(Some(Duration::from_secs(20).try_into()?));
    let mut config = ClientConfig::new(Arc::new(
        quinn::crypto::rustls::QuicClientConfig::try_from(tls)?,
    ));
    config.transport_config(Arc::new(transport));

    let mut last_error = anyhow!("the relay name did not resolve");
    for addr in tokio::net::lookup_host((host, port)).await? {
        let bind: SocketAddr = if addr.is_ipv4() {
            ([0, 0, 0, 0], 0).into()
        } else {
            (std::net::Ipv6Addr::UNSPECIFIED, 0).into()
        };
        let attempt = async {
            let endpoint = Endpoint::client(bind)?;
            endpoint.set_default_client_config(config.clone());
            let conn = timeout(TIMEOUT, endpoint.connect(addr, host)?).await??;
            anyhow::Ok((endpoint, conn))
        };
        match attempt.await {
            Ok(ok) => return Ok(ok),
            Err(e) => last_error = e,
        }
    }
    Err(last_error)
}

/// Writes a control message: VarInt length, then JSON.
async fn send_message(send: &mut SendStream, json: &str) -> Result<()> {
    let mut len = json.len();
    let mut packet = Vec::with_capacity(json.len() + 2);
    while len >= 0x80 {
        packet.push(len as u8 | 0x80);
        len >>= 7;
    }
    packet.push(len as u8);
    packet.extend_from_slice(json.as_bytes());
    send.write_all(&packet).await?;
    Ok(())
}

struct Control {
    recv: RecvStream,
    buf: Vec<u8>,
}

impl Control {
    /// Cancel safe: partial data stays in `buf`.
    async fn next(&mut self) -> Result<Value> {
        loop {
            if let Some(msg) = take_message(&mut self.buf) {
                return Ok(msg);
            }
            if self.buf.len() > 64 * 1024 {
                bail!("relay sent an unreadable control message");
            }
            let mut chunk = [0u8; 1024];
            let n = self
                .recv
                .read(&mut chunk)
                .await?
                .context("relay closed the control channel")?;
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }
}

/// Takes the next JSON message out of `buf`, skipping whatever length prefix
/// precedes it. The relay writes a single raw byte where the mod's own
/// messages use a VarInt, so finding the JSON itself works with either.
fn take_message(buf: &mut Vec<u8>) -> Option<Value> {
    let mut from = 0;
    while let Some(offset) = buf[from..].iter().position(|&b| b == b'{') {
        let start = from + offset;
        let mut values = serde_json::Deserializer::from_slice(&buf[start..]).into_iter::<Value>();
        match values.next() {
            Some(Ok(value)) if value.get("kind").is_some() => {
                let end = start + values.byte_offset();
                buf.drain(..end);
                return Some(value);
            }
            Some(Err(e)) if e.is_eof() => break,
            _ => from = start + 1,
        }
    }
    None
}

/// Bridges one guest stream from the relay to the local Minecraft server.
async fn bridge(
    send: SendStream,
    recv: RecvStream,
    lookup: PortLookup,
    log: LogSink,
    tunnel: Arc<Tunnel>,
) {
    if tunnel.guests.load(Ordering::Relaxed) >= MAX_GUESTS {
        return;
    }
    let Some(port) = lookup() else {
        return;
    };
    let tcp = match timeout(TIMEOUT, TcpStream::connect(("127.0.0.1", port))).await {
        Ok(Ok(stream)) => stream,
        _ => return,
    };
    let _ = tcp.set_nodelay(true);
    tunnel.guests.fetch_add(1, Ordering::Relaxed);
    log("[Community] Guest connected via e4mc relay.");
    let _ = pipe(tcp, send, recv).await;
    tunnel.guests.fetch_sub(1, Ordering::Relaxed);
}

async fn pipe(mut tcp: TcpStream, mut send: SendStream, mut recv: RecvStream) -> Result<()> {
    let (mut tcp_read, mut tcp_write) = tcp.split();
    let up = async {
        tokio::io::copy(&mut tcp_read, &mut send).await?;
        send.finish().map_err(|e| anyhow!(e.to_string()))?;
        let _ = timeout(Duration::from_secs(5), send.stopped()).await;
        anyhow::Ok(())
    };
    let down = async {
        tokio::io::copy(&mut recv, &mut tcp_write).await?;
        anyhow::Ok(())
    };
    tokio::pin!(up, down);
    tokio::select! {
        result = &mut up => result,
        result = &mut down => {
            if result.is_err() {
                let _ = timeout(Duration::from_secs(2), up).await;
            }
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_message_reads_varint_prefixed_json() {
        let mut buf = vec![28u8];
        buf.extend_from_slice(br#"{"kind":"domain_seen"}"#);
        let msg = take_message(&mut buf).expect("one message");
        assert_eq!(msg["kind"], "domain_seen");
        assert!(buf.is_empty());
    }

    #[test]
    fn take_message_waits_for_the_rest_of_a_split_message() {
        let mut buf = vec![28u8];
        buf.extend_from_slice(br#"{"kind":"dom"#);
        assert!(take_message(&mut buf).is_none());
        buf.extend_from_slice(br#"ain_seen"}"#);
        let msg = take_message(&mut buf).expect("completed message");
        assert_eq!(msg["kind"], "domain_seen");
    }

    #[test]
    fn take_message_reads_two_messages_and_skips_garbage() {
        // Length bytes and noise before the JSON must not matter.
        let mut buf = vec![9u8, b'x'];
        buf.extend_from_slice(br#"{"kind":"a"}"#);
        buf.extend_from_slice(br#"{"kind":"b","n":2}"#);
        assert_eq!(take_message(&mut buf).unwrap()["kind"], "a");
        let second = take_message(&mut buf).unwrap();
        assert_eq!(second["kind"], "b");
        assert_eq!(second["n"], 2);
        assert!(buf.is_empty());
    }
}
