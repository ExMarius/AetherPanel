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
    net::{TcpStream, UdpSocket},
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
/// Simultaneous guest streams bridged through one tunnel (game + voice
/// streams share the count: a player with e4mc voice uses two).
const MAX_GUESTS: usize = 256;
/// Magic payload that marks a guest stream as a voice tunnel instead of a
/// game connection. The player's mod sends it right after a status-type
/// handshake addressed to this domain; the relay routes both by that
/// handshake, and this side demultiplexes by the magic.
const VOICE_MAGIC: &[u8] = b"AETHER-VOICE-1";
/// Largest single framed message accepted on a guest stream (voice
/// datagrams and handshakes are far below this).
const MAX_FRAME_BYTES: usize = 16 * 1024;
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
    voice_port: u16,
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
pub async fn domain_for(
    listing: &str,
    lookup: PortLookup,
    log: LogSink,
    voice_port: u16,
) -> Option<String> {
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
                    voice_port,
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

/// The currently assigned domain for `listing`, if its tunnel is already
/// up. Never starts anything — used by the mod-free address publisher,
/// which only advertises addresses that already exist.
pub fn peek_domain(listing: &str) -> Option<String> {
    let map = tunnels().lock().unwrap_or_else(|p| p.into_inner());
    let tunnel = map.get(listing)?;
    tunnel
        .domain
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}

/// Keeps one relay session up: connect, serve guests, retry with backoff.
async fn run_tunnel(tunnel: Arc<Tunnel>, lookup: PortLookup, log: LogSink) {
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
            let mut endpoint = Endpoint::client(bind)?;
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

/// Bridges one guest stream from the relay. The first packet decides what
/// the stream is: a login handshake is a game connection (bridged to the
/// Minecraft server untouched), while a status handshake followed by
/// [`VOICE_MAGIC`] is a voice tunnel (datagrams relayed to the local voice
/// server, one UDP socket per player so the voice server sees distinct
/// clients). Anything else (a real server-list ping) is bridged to the game
/// server as a game connection, so the Minecraft server answers it itself.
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
    tunnel.guests.fetch_add(1, Ordering::Relaxed);
    let _ = bridge_inner(send, recv, port, &tunnel, &log).await;
    tunnel.guests.fetch_sub(1, Ordering::Relaxed);
}

async fn bridge_inner(
    mut send: SendStream,
    mut recv: RecvStream,
    port: u16,
    tunnel: &Arc<Tunnel>,
    log: &LogSink,
) -> Result<()> {
    let first = timeout(TIMEOUT, read_frame(&mut recv))
        .await
        .ok()
        .flatten()
        .context("guest sent no handshake")?;
    if handshake_next_state(&first) == Some(1) {
        // Status: either a voice tunnel (magic next) or a server-list ping.
        let second = timeout(TIMEOUT, read_frame(&mut recv)).await.ok().flatten();
        match second {
            Some(second) if second == VOICE_MAGIC => {
                return voice_relay(send, recv, tunnel, log).await;
            }
            other => {
                let mut prelude = frame_bytes(&first);
                if let Some(second) = other {
                    prelude.extend_from_slice(&frame_bytes(&second));
                }
                return bridge_game(prelude, send, recv, port, log).await;
            }
        }
    }
    bridge_game(frame_bytes(&first), send, recv, port, log).await
}

/// Bridges a game connection: writes the already-read opening frames to the
/// local Minecraft server, then copies both directions until either ends.
async fn bridge_game(
    prelude: Vec<u8>,
    send: SendStream,
    recv: RecvStream,
    port: u16,
    log: &LogSink,
) -> Result<()> {
    let tcp = timeout(TIMEOUT, TcpStream::connect(("127.0.0.1", port)))
        .await
        .context("local connect timed out")??;
    let _ = tcp.set_nodelay(true);
    log("[Community] Guest connected via e4mc relay.");
    pipe(tcp, send, recv, &prelude).await
}

/// Relays voice datagrams between one guest stream and the local voice
/// server. The per-stream UDP socket makes this player a distinct voice
/// client on the server, exactly as a direct UDP connection would.
async fn voice_relay(
    mut send: SendStream,
    mut recv: RecvStream,
    tunnel: &Arc<Tunnel>,
    log: &LogSink,
) -> Result<()> {
    let udp = Arc::new(UdpSocket::bind("127.0.0.1:0").await?);
    udp.connect(("127.0.0.1", tunnel.voice_port)).await?;
    log("[Community] Voice connected via e4mc relay.");
    let reader_udp = udp.clone();
    let reader = tokio::spawn(async move {
        while let Some(payload) = read_frame(&mut recv).await {
            if reader_udp.send(&payload).await.is_err() {
                break;
            }
        }
    });
    let mut buf = vec![0u8; MAX_FRAME_BYTES];
    let mut result = Ok(());
    loop {
        match udp.recv(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                if write_frame(&mut send, &buf[..n]).await.is_err() {
                    result = Err(anyhow!("voice stream write failed"));
                    break;
                }
            }
            Err(_) => break,
        }
    }
    reader.abort();
    result
}

/// Reads one VarInt-framed packet from a guest stream.
async fn read_frame(recv: &mut RecvStream) -> Option<Vec<u8>> {
    let mut len: usize = 0;
    let mut shift: u32 = 0;
    loop {
        let mut byte = [0u8; 1];
        recv.read_exact(&mut byte).await.ok()?;
        len |= usize::try_from(byte[0] & 0x7F).ok()? << shift;
        shift += 7;
        if byte[0] & 0x80 == 0 {
            break;
        }
        if shift > 28 {
            return None;
        }
    }
    if len > MAX_FRAME_BYTES {
        return None;
    }
    let mut buf = vec![0u8; len];
    recv.read_exact(&mut buf).await.ok()?;
    Some(buf)
}

/// Writes a payload as one VarInt-framed packet.
async fn write_frame(send: &mut SendStream, payload: &[u8]) -> Result<()> {
    send.write_all(&frame_bytes(payload)).await?;
    Ok(())
}

fn frame_bytes(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 2);
    let mut len = payload.len();
    while len >= 0x80 {
        out.push(len as u8 | 0x80);
        len >>= 7;
    }
    out.push(len as u8);
    out.extend_from_slice(payload);
    out
}

fn frame_varint(payload: &[u8], pos: &mut usize) -> Option<i64> {
    let mut value: i64 = 0;
    let mut shift: u32 = 0;
    loop {
        let byte = *payload.get(*pos)?;
        *pos += 1;
        value |= i64::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
        shift += 7;
        if shift > 28 {
            return None;
        }
    }
}

/// The next-state field of a handshake packet payload (1 = status, 2 = login).
fn handshake_next_state(payload: &[u8]) -> Option<i64> {
    let mut pos = 0;
    if frame_varint(payload, &mut pos)? != 0 {
        return None;
    }
    frame_varint(payload, &mut pos)?; // protocol version
    let address_len = frame_varint(payload, &mut pos)?;
    if !(0..=32767).contains(&address_len) {
        return None;
    }
    pos = pos.checked_add(address_len as usize)?;
    pos += 2; // server port
    frame_varint(payload, &mut pos)
}

async fn pipe(
    mut tcp: TcpStream,
    mut send: SendStream,
    mut recv: RecvStream,
    prelude: &[u8],
) -> Result<()> {
    let (mut tcp_read, mut tcp_write) = tcp.split();
    tcp_write.write_all(prelude).await?;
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
    fn handshake_next_state_distinguishes_login_from_status() {
        fn handshake(address: &str, next_state: i64) -> Vec<u8> {
            let mut payload = vec![0u8, 47]; // packet id, protocol
            payload.push(address.len() as u8);
            payload.extend_from_slice(address.as_bytes());
            payload.extend_from_slice(&[0x63, 0xDD]); // port 25565
            payload.push(next_state as u8);
            payload
        }
        assert_eq!(handshake_next_state(&handshake("127.0.0.1", 2)), Some(2));
        assert_eq!(handshake_next_state(&handshake("host.example", 1)), Some(1));
        assert_eq!(handshake_next_state(&[0x01, 0x02]), None);
        assert_eq!(handshake_next_state(&[]), None);
    }

    #[test]
    fn frame_bytes_round_trips_through_the_varint_prefix() {
        let framed = frame_bytes(b"hello");
        assert_eq!(framed, vec![5, b'h', b'e', b'l', b'l', b'o']);
        let big = vec![7u8; 300];
        let framed = frame_bytes(&big);
        assert_eq!(&framed[..2], &[0xAC, 0x02]); // 300 as VarInt
        assert_eq!(&framed[2..], big.as_slice());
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
