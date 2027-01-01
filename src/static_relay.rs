//! Static-address relay: your own e4mc replacement on a VPS you own.
//!
//! e4mc gives every host a rotating domain (it changes on every tunnel
//! restart). This relay instead terminates on a server with a fixed
//! public address (a cheap VPS with a static IP, or a DDNS name that
//! points at it): players always join `<relay-host>:<public-port>`,
//! which never changes.
//!
//! How it works:
//!
//! * The **owner** runs the same panel binary on the VPS as
//!   `aetherpanel --static-relay-server relay.toml`. The tunnel port
//!   accepts outbound connections from member panels; one public port
//!   per member accepts player connections.
//! * Each **member panel** keeps a small pool of idle outbound TCP
//!   connections to the relay (authenticated with the member's own
//!   token, issued by the owner). When a player connects to the
//!   member's public port, the relay hands that player's stream to one
//!   pooled connection; the panel then dials its local Minecraft
//!   server and pipes bytes both ways. Outbound-only, so it works
//!   behind CGNAT with no port forwarding and no per-member account —
//!   the owner just hands out (host, tunnel port, token, public port)
//!   quadruples, one per member, good for 100+ servers on one VPS.
//!
//! On top of owner-issued member entries, the relay can also run the
//! free **panel tunnel service**: any panel presenting its stable
//! identity gets a port from a configured range (deterministically
//! derived from the identity, so the same panel lands on the same
//! port again), and the reply tells the client the assigned port.
//! That is how every AetherPanel user gets a fixed, free player
//! address with zero configuration — the panel ships with the
//! owner's relay hostnames compiled in (`DEFAULT_RELAYS`).
//!
//! v1 limitation: one tunnel forwards to one local Minecraft port (the
//! panel's first listed server). Other servers on the same panel keep
//! publishing their own direct/e4mc addresses as before, and e4mc
//! stays enabled as an automatic fallback everywhere.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex as AsyncMutex;

const PROTOCOL: &str = "AETHER-RELAY/1";
const POOL_CONNECTIONS: usize = 6;
pub const DEFAULT_TUNNEL_PORT: u16 = 7000;

/// Default public tunnel-service endpoints shipped with the panel, so
/// every user gets a free fixed address with zero configuration. The
/// project owner replaces these with the real relay hostnames (each
/// `host:tunnel-port`, run with a `[service]` section — see docs)
/// before public releases. Users can override them in the Comunitate
/// tab (`tunnel_relays` in config.toml); an empty list there means
/// these defaults.
pub const DEFAULT_RELAYS: &[&str] = &["tunnel.aetherpanel.example:7000"];

// ---------------------------------------------------------------------
// Relay server (owner side)
// ---------------------------------------------------------------------

/// One member's entry in the relay server config file.
#[derive(Debug, Clone, Deserialize)]
pub struct RelayMember {
    pub id: String,
    pub token: String,
    /// Public port players connect to (on the relay's public address).
    pub port: u16,
}

/// `relay.toml` for `--static-relay-server`.
#[derive(Debug, Clone, Deserialize)]
pub struct RelayServerConfig {
    /// Tunnel listen address members connect to, e.g. `0.0.0.0:7000`.
    pub listen: String,
    /// Host interface for the public player ports.
    #[serde(default = "default_bind")]
    pub bind: String,
    pub members: Vec<RelayMember>,
    /// Optional free panel-tunnel service: automatic identity-based
    /// public port allocation for any panel that presents a stable
    /// identity. Static members above keep working unchanged.
    #[serde(default)]
    pub service: Option<ServiceConfig>,
}

/// Automatic allocation range for the panel tunnel service.
#[derive(Debug, Clone, Deserialize)]
pub struct ServiceConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// First public port of the allocation range.
    #[serde(default = "default_service_start")]
    pub start: u16,
    /// Number of ports in the range.
    #[serde(default = "default_service_count")]
    pub count: u16,
}

fn default_true() -> bool {
    true
}

fn default_service_start() -> u16 {
    40000
}

fn default_service_count() -> u16 {
    1000
}

fn default_bind() -> String {
    "0.0.0.0".to_string()
}

type Pools = Arc<AsyncMutex<HashMap<String, Arc<AsyncMutex<VecDeque<TcpStream>>>>>>;

async fn pool_for(pools: &Pools, key: &str) -> Arc<AsyncMutex<VecDeque<TcpStream>>> {
    let mut map = pools.lock().await;
    map.entry(key.to_string())
        .or_insert_with(|| Arc::new(AsyncMutex::new(VecDeque::new())))
        .clone()
}

/// Runtime state of the automatic panel-tunnel service.
struct ServiceState {
    config: ServiceConfig,
    bind_host: String,
    /// identity -> assigned public port (this relay process-uptime).
    allocations: AsyncMutex<HashMap<String, u16>>,
    /// Ports taken by static members, allocations, or failed binds.
    used: AsyncMutex<HashSet<u16>>,
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Deterministically derives a free port for an identity: FNV-1a hash
/// offset into the range, then linear probing past used ports. The
/// same identity therefore lands on the same port across reconnects
/// and relay restarts, as long as it is still free.
fn derive_port(config: &ServiceConfig, identity: &str, used: &HashSet<u16>) -> Option<u16> {
    if config.count == 0 {
        return None;
    }
    let range_start = u64::from(config.start);
    let range_count = u64::from(config.count);
    let first = fnv1a64(identity.as_bytes()) % range_count;
    for step in 0..range_count {
        let port = (range_start + (first + step) % range_count) as u16;
        if !used.contains(&port) {
            return Some(port);
        }
    }
    None
}

/// Runs the relay server from its config file. Never returns on
/// success (it serves forever).
pub async fn run_server(config_path: &Path) -> Result<()> {
    let text = tokio::fs::read_to_string(config_path)
        .await
        .with_context(|| format!("reading {}", config_path.display()))?;
    let config: RelayServerConfig = toml::from_str(&text)
        .with_context(|| format!("invalid {}", config_path.display()))?;
    let service_enabled = config
        .service
        .as_ref()
        .map(|service| service.enabled)
        .unwrap_or(false);
    if config.members.is_empty() && !service_enabled {
        bail!("relay config has no members and the tunnel service is disabled");
    }
    if let Some(service) = &config.service {
        if service.enabled
            && (service.count == 0
                || service.start == 0
                || service.start as u32 + service.count as u32 > 65536)
        {
            bail!(
                "invalid tunnel service range: start={} count={}",
                service.start,
                service.count
            );
        }
    }
    let tunnel = TcpListener::bind(&config.listen)
        .await
        .with_context(|| format!("binding relay tunnel address {}", config.listen))?;
    let mut players = Vec::new();
    let mut seen_ports = std::collections::HashSet::new();
    for member in &config.members {
        if member.token.trim().is_empty() {
            bail!("relay member {:?} has an empty token", member.id);
        }
        if !seen_ports.insert(member.port) {
            bail!("relay public port {} is configured twice", member.port);
        }
        let addr = format!("{}:{}", config.bind, member.port);
        let listener = TcpListener::bind(&addr)
            .await
            .with_context(|| format!("binding relay public port {addr}"))?;
        players.push((member.token.clone(), listener));
    }
    eprintln!(
        "static relay: {} member(s), tunnel on {}, public ports {}",
        config.members.len(),
        config.listen,
        config
            .members
            .iter()
            .map(|m| m.port.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    serve(tunnel, players, config.members, config.service, config.bind.clone()).await
}

/// Serves pre-bound listeners forever: the tunnel listener plus one
/// player listener per member (paired with the member's token).
pub async fn serve(
    tunnel: TcpListener,
    players: Vec<(String, TcpListener)>,
    members: Vec<RelayMember>,
    service: Option<ServiceConfig>,
    bind_host: String,
) -> Result<()> {
    let member_ports: HashSet<u16> = members.iter().map(|member| member.port).collect();
    let by_token: Arc<HashMap<String, RelayMember>> = Arc::new(
        members
            .into_iter()
            .map(|m| (m.token.clone(), m))
            .collect(),
    );
    let pools: Pools = Arc::new(AsyncMutex::new(
        by_token
            .keys()
            .map(|token| (token.clone(), Arc::new(AsyncMutex::new(VecDeque::new()))))
            .collect(),
    ));
    let service_state: Option<Arc<ServiceState>> =
        service.filter(|config| config.enabled).map(|config| {
            Arc::new(ServiceState {
                config,
                bind_host,
                allocations: AsyncMutex::new(HashMap::new()),
                used: AsyncMutex::new(member_ports),
            })
        });

    // Tunnel connections from member panels: authenticate, then park
    // the connection in that member's idle pool.
    {
        let by_token = by_token.clone();
        let pools = pools.clone();
        let service_state = service_state.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = tunnel.accept().await else {
                    continue;
                };
                let by_token = by_token.clone();
                let pools = pools.clone();
                let service_state = service_state.clone();
                tokio::spawn(async move {
                    handle_tunnel(stream, by_token, pools, service_state).await;
                });
            }
        });
    }

    // Player connections on each member's public port.
    for (token, listener) in players {
        let pools = pools.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    continue;
                };
                let pools = pools.clone();
                let token = token.clone();
                tokio::spawn(async move {
                    handle_player(stream, token, pools).await;
                });
            }
        });
    }

    std::future::pending::<Result<()>>().await
}

async fn handle_tunnel(
    stream: TcpStream,
    by_token: Arc<HashMap<String, RelayMember>>,
    pools: Pools,
    service: Option<Arc<ServiceState>>,
) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let read = tokio::time::timeout(Duration::from_secs(15), reader.read_line(&mut line)).await;
    let hello = match read {
        Ok(Ok(_n)) => parse_hello(&line),
        _ => None,
    };
    let resolved: Option<(String, u16)> = match &hello {
        Some(Hello::Member(token)) => by_token.get(token).map(|member| (token.clone(), member.port)),
        Some(Hello::Auto(identity)) => match &service {
            Some(state) => ensure_identity_listener(state, identity, &pools)
                .await
                .map(|port| (identity.clone(), port)),
            None => None,
        },
        None => None,
    };
    match resolved {
        Some((key, port)) => {
            if reader
                .get_mut()
                .write_all(format!("OK {port}\n").as_bytes())
                .await
                .is_ok()
            {
                let conn = reader.into_inner();
                pool_for(&pools, &key).await.lock().await.push_back(conn);
            }
        }
        None => {
            let _ = reader.get_mut().write_all(b"ERR\n").await;
        }
    }
}

/// Returns the identity's allocated public port, binding its player
/// listener on first sight (and probing the next ports when a
/// candidate is taken outside our registry).
async fn ensure_identity_listener(
    state: &ServiceState,
    identity: &str,
    pools: &Pools,
) -> Option<u16> {
    {
        let allocations = state.allocations.lock().await;
        if let Some(port) = allocations.get(identity) {
            return Some(*port);
        }
    }
    loop {
        let candidate = {
            let used = state.used.lock().await;
            derive_port(&state.config, identity, &used)
        };
        let port = candidate?;
        match TcpListener::bind((state.bind_host.as_str(), port)).await {
            Ok(listener) => {
                state.used.lock().await.insert(port);
                state
                    .allocations
                    .lock()
                    .await
                    .insert(identity.to_string(), port);
                let pools = pools.clone();
                let key = identity.to_string();
                tokio::spawn(async move {
                    loop {
                        let Ok((stream, _)) = listener.accept().await else {
                            continue;
                        };
                        let pools = pools.clone();
                        let key = key.clone();
                        tokio::spawn(async move {
                            handle_player(stream, key, pools).await;
                        });
                    }
                });
                return Some(port);
            }
            Err(_) => {
                state.used.lock().await.insert(port);
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Hello {
    Member(String),
    Auto(String),
}

/// Parses `AETHER-RELAY/1 <token> <local-port>` (static member) or
/// `AETHER-RELAY/1 auto <identity> <local-port>` (panel tunnel service).
fn parse_hello(line: &str) -> Option<Hello> {
    let mut parts = line.split_whitespace();
    if parts.next()? != PROTOCOL {
        return None;
    }
    let token = parts.next()?;
    if token == "auto" {
        let identity = parts.next()?;
        let _local_port: u16 = parts.next()?.parse().ok()?;
        (!identity.is_empty()).then(|| Hello::Auto(identity.to_string()))
    } else {
        let _local_port: u16 = parts.next()?.parse().ok()?;
        Some(Hello::Member(token.to_string()))
    }
}

async fn handle_player(player: TcpStream, token: String, pools: Pools) {
    let mut player = player;
    let queue = { pools.lock().await.get(&token).cloned() };
    let Some(queue) = queue else {
        return;
    };
    // Try pooled connections until one accepts the assignment; panel
    // connections can die while idle (panel restarted, network blip).
    loop {
        let next = queue.lock().await.pop_front();
        let mut conn = match next {
            Some(conn) => conn,
            None => return, // member panel offline: close the player stream
        };
        if conn.write_all(b"DATA\n").await.is_err() {
            continue;
        }
        let _ = tokio::io::copy_bidirectional(&mut player, &mut conn).await;
        return;
    }
}

// ---------------------------------------------------------------------
// Member panel client
// ---------------------------------------------------------------------

/// Persisted panel settings for the static relay (file side).
#[derive(Default, Clone, Copy)]
pub struct FileSettings<'a> {
    pub host: Option<&'a str>,
    pub token: Option<&'a str>,
    pub tunnel_port: Option<&'a str>,
    pub public_port: Option<&'a str>,
}

/// Effective member-side settings (no local port: the watcher supplies
/// the panel's first server port).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientSettings {
    pub host: String,
    pub tunnel_port: u16,
    pub token: String,
    pub public_port: u16,
}

/// Full client configuration for one tunnel session.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    pub host: String,
    pub tunnel_port: u16,
    pub token: String,
    pub public_port: u16,
    pub local_port: u16,
    /// Panel tunnel service mode: present the stable panel identity
    /// instead of a member token; the relay allocates the port.
    pub auto_identity: Option<String>,
}

/// Resolves the effective settings: environment wins over the
/// persisted panel settings, per field.
pub fn resolve(file: FileSettings) -> Option<ClientSettings> {
    let host = std::env::var("AETHER_STATIC_RELAY_HOST").ok();
    let token = std::env::var("AETHER_STATIC_RELAY_TOKEN").ok();
    let tunnel_port = std::env::var("AETHER_STATIC_RELAY_PORT").ok();
    let public_port = std::env::var("AETHER_STATIC_RELAY_PUBLIC_PORT").ok();
    let env = FileSettings {
        host: host.as_deref(),
        token: token.as_deref(),
        tunnel_port: tunnel_port.as_deref(),
        public_port: public_port.as_deref(),
    };
    resolve_parts(env, file)
}

fn resolve_parts(env: FileSettings, file: FileSettings) -> Option<ClientSettings> {
    fn first_present<'a>(values: [Option<&'a str>; 2]) -> Option<&'a str> {
        values
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|v| !v.is_empty())
    }
    let host = first_present([env.host, file.host])?.to_string();
    let token = first_present([env.token, file.token])?.to_string();
    let public_port: u16 = first_present([env.public_port, file.public_port])?.parse().ok()?;
    if public_port == 0 {
        return None;
    }
    let tunnel_port = first_present([env.tunnel_port, file.tunnel_port])
        .and_then(|raw| raw.parse::<u16>().ok())
        .filter(|port| *port != 0)
        .unwrap_or(DEFAULT_TUNNEL_PORT);
    Some(ClientSettings {
        host,
        tunnel_port,
        token,
        public_port,
    })
}

/// The address players use, e.g. `relay.example.ro:30001` (IPv6 hosts
/// get brackets).
pub fn display_address(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Parses a tunnel endpoint `host:tunnel-port` (IPv6 hosts in
/// brackets: `[2001:db8::1]:7000`).
pub fn parse_endpoint(endpoint: &str) -> Option<(String, u16)> {
    let endpoint = endpoint.trim();
    if let Some(rest) = endpoint.strip_prefix('[') {
        let (host, port) = rest.split_once("]:")?;
        Some((host.to_string(), port.parse().ok()?))
    } else {
        let (host, port) = endpoint.rsplit_once(':')?;
        Some((host.to_string(), port.parse().ok()?))
    }
}

/// Runs the member-side tunnel pool forever (until aborted). Updates
/// `established` with the number of currently authenticated pooled
/// connections; the watcher publishes the static address while it is
/// above zero.
pub async fn run_client(
    config: ClientConfig,
    established: Arc<AtomicUsize>,
    assigned: Arc<std::sync::Mutex<Option<u16>>>,
) {
    let mut handles = Vec::new();
    for _ in 0..POOL_CONNECTIONS {
        let config = config.clone();
        let established = established.clone();
        let assigned = assigned.clone();
        handles.push(tokio::spawn(async move {
            worker(config, established, assigned).await;
        }));
    }
    for handle in handles {
        let _ = handle.await;
    }
}

async fn worker(
    config: ClientConfig,
    established: Arc<AtomicUsize>,
    assigned: Arc<std::sync::Mutex<Option<u16>>>,
) {
    loop {
        let _ = session(&config, &established, &assigned).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn session(
    config: &ClientConfig,
    established: &Arc<AtomicUsize>,
    assigned: &Arc<std::sync::Mutex<Option<u16>>>,
) -> Result<()> {
    let addrs: Vec<std::net::SocketAddr> =
        tokio::net::lookup_host((config.host.as_str(), config.tunnel_port))
            .await
            .with_context(|| format!("resolving relay host {}", config.host))?
            .collect();
    let addr = addrs
        .first()
        .copied()
        .ok_or_else(|| anyhow::anyhow!("relay host {} did not resolve", config.host))?;
    let mut stream = TcpStream::connect(addr)
        .await
        .with_context(|| format!("connecting to relay at {addr}"))?;
    let hello = match &config.auto_identity {
        Some(identity) => format!("{PROTOCOL} auto {identity} {}\n", config.local_port),
        None => format!("{PROTOCOL} {} {}\n", config.token, config.local_port),
    };
    stream.write_all(hello.as_bytes()).await?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let read = tokio::time::timeout(Duration::from_secs(15), reader.read_line(&mut line)).await;
    match read {
        Ok(Ok(_)) => {
            let mut parts = line.split_whitespace();
            if parts.next() != Some("OK") {
                bail!("relay rejected the handshake");
            }
            if let Some(port) = parts.next().and_then(|text| text.parse::<u16>().ok()) {
                *assigned.lock().unwrap() = Some(port);
            }
        }
        Ok(Err(err)) => return Err(err.into()),
        Err(_) => bail!("relay handshake timed out"),
    }
    established.fetch_add(1, Ordering::SeqCst);
    let result = serve_streams(&mut reader, config.local_port).await;
    established.fetch_sub(1, Ordering::SeqCst);
    result
}

/// Waits for player-stream assignments (`DATA`) on one pooled
/// connection, piping each to the local Minecraft server.
async fn serve_streams(reader: &mut BufReader<TcpStream>, local_port: u16) -> Result<()> {
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            return Ok(()); // relay closed the connection; reconnect
        }
        if line.trim() != "DATA" {
            continue;
        }
        let mut local = match TcpStream::connect(("127.0.0.1", local_port)).await {
            Ok(stream) => stream,
            Err(_) => return Ok(()), // local server down: drop so the player fails fast
        };
        let _ = tokio::io::copy_bidirectional(reader, &mut local).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn file_settings<'a>(
        host: Option<&'a str>,
        token: Option<&'a str>,
        tunnel_port: Option<&'a str>,
        public_port: Option<&'a str>,
    ) -> FileSettings<'a> {
        FileSettings {
            host,
            token,
            tunnel_port,
            public_port,
        }
    }

    #[test]
    fn relay_server_config_parses() {
        let text = r#"
listen = "0.0.0.0:7000"
bind = "0.0.0.0"

[[members]]
id = "server1"
token = "secret-server1"
port = 30001

[[members]]
id = "server2"
token = "secret-server2"
port = 30002
"#;
        let config: RelayServerConfig = toml::from_str(text).unwrap();
        assert_eq!(config.members.len(), 2);
        assert_eq!(config.members[0].port, 30001);
        assert_eq!(config.bind, "0.0.0.0");
        // bind defaults when omitted.
        let minimal: RelayServerConfig =
            toml::from_str("listen = \"0.0.0.0:7000\"\nmembers = []\n").unwrap();
        assert_eq!(minimal.bind, "0.0.0.0");
    }

    #[test]
    fn settings_resolve_env_over_file() {
        let none = FileSettings::default();
        let from_file = resolve_parts(
            none,
            file_settings(Some("203.0.113.9"), Some("tok"), None, Some("30001")),
        )
        .unwrap();
        assert_eq!(from_file.host, "203.0.113.9");
        assert_eq!(from_file.tunnel_port, DEFAULT_TUNNEL_PORT);
        assert_eq!(from_file.public_port, 30001);
        // Environment wins per field.
        let mixed = resolve_parts(
            file_settings(None, Some("envtok"), Some("7100"), None),
            file_settings(Some("203.0.113.9"), Some("tok"), None, Some("30001")),
        )
        .unwrap();
        assert_eq!(mixed.token, "envtok");
        assert_eq!(mixed.tunnel_port, 7100);
        assert_eq!(mixed.host, "203.0.113.9");
        // Incomplete settings resolve to nothing.
        assert_eq!(
            resolve_parts(none, file_settings(Some("h"), None, None, Some("30001"))),
            None
        );
        assert_eq!(
            resolve_parts(none, file_settings(Some("h"), Some("t"), None, Some("bad"))),
            None
        );
    }

    #[test]
    fn hello_parses_both_modes() {
        assert!(matches!(
            parse_hello("AETHER-RELAY/1 secret 25565\n"),
            Some(Hello::Member(t)) if t == "secret"
        ));
        assert!(matches!(
            parse_hello("AETHER-RELAY/1 auto identity-abc 25565\n"),
            Some(Hello::Auto(id)) if id == "identity-abc"
        ));
        assert_eq!(parse_hello("garbage\n"), None);
        assert_eq!(parse_hello("AETHER-RELAY/1 secret notaport\n"), None);
        assert_eq!(parse_hello("AETHER-RELAY/1 auto\n"), None);
    }

    #[test]
    fn service_port_derivation_is_stable_and_skips_used() {
        let config = ServiceConfig {
            enabled: true,
            start: 40000,
            count: 1000,
        };
        let used = HashSet::new();
        let first = derive_port(&config, "identity-a", &used).unwrap();
        let again = derive_port(&config, "identity-a", &used).unwrap();
        assert_eq!(first, again);
        assert!((40000..41000).contains(&first));
        let mut used = HashSet::new();
        used.insert(first);
        let probed = derive_port(&config, "identity-a", &used).unwrap();
        assert_ne!(probed, first);
        assert!((40000..41000).contains(&probed));
        let full: HashSet<u16> = (40000..41000).collect();
        assert_eq!(derive_port(&config, "identity-a", &full), None);
        assert_eq!(
            derive_port(
                &ServiceConfig { enabled: true, start: 40000, count: 0 },
                "identity-a",
                &HashSet::new()
            ),
            None
        );
    }

    #[test]
    fn service_config_parses() {
        let text = "listen = \"0.0.0.0:7000\"\nmembers = []\n\n[service]\nstart = 45000\ncount = 500\n";
        let config: RelayServerConfig = toml::from_str(text).unwrap();
        let service = config.service.unwrap();
        assert!(service.enabled);
        assert_eq!(service.start, 45000);
        assert_eq!(service.count, 500);
    }

    #[test]
    fn endpoints_parse() {
        assert_eq!(
            parse_endpoint("relay.example.ro:7000"),
            Some(("relay.example.ro".to_string(), 7000))
        );
        assert_eq!(
            parse_endpoint("[2001:db8::1]:7000"),
            Some(("2001:db8::1".to_string(), 7000))
        );
        assert_eq!(parse_endpoint("no-port-here"), None);
        assert_eq!(parse_endpoint("host:notaport"), None);
    }

    async fn start_echo_server() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    continue;
                };
                tokio::spawn(async move {
                    let (mut rd, mut wr) = stream.into_split();
                    let _ = tokio::io::copy(&mut rd, &mut wr).await;
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn player_bytes_flow_through_relay_to_local_server() {
        let echo_port = start_echo_server().await;
        let tunnel = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let tunnel_port = tunnel.local_addr().unwrap().port();
        let player_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let public_port = player_listener.local_addr().unwrap().port();
        let members = vec![RelayMember {
            id: "server1".to_string(),
            token: "secret".to_string(),
            port: public_port,
        }];
        let relay_task = tokio::spawn(serve(tunnel, vec![("secret".to_string(), player_listener)], members, None, "127.0.0.1".to_string()));

        let established = Arc::new(AtomicUsize::new(0));
        let client = ClientConfig {
            host: "127.0.0.1".to_string(),
            tunnel_port,
            token: "secret".to_string(),
            public_port,
            local_port: echo_port,
            auto_identity: None,
        };
        let assigned = Arc::new(std::sync::Mutex::new(None));
        let client_task = tokio::spawn(run_client(client, established.clone(), assigned));
        // Wait for the pool to authenticate.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while established.load(Ordering::SeqCst) == 0 {
            assert!(tokio::time::Instant::now() < deadline, "pool never connected");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        let mut player = TcpStream::connect(("127.0.0.1", public_port)).await.unwrap();
        player.write_all(b"hello relay").await.unwrap();
        let mut buf = [0u8; 11];
        tokio::time::timeout(Duration::from_secs(10), player.read_exact(&mut buf))
            .await
            .expect("echo arrives")
            .unwrap();
        assert_eq!(&buf, b"hello relay");

        client_task.abort();
        relay_task.abort();
    }

    #[tokio::test]
    async fn wrong_token_is_rejected() {
        let tunnel = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let tunnel_port = tunnel.local_addr().unwrap().port();
        let player_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let members = vec![RelayMember {
            id: "server1".to_string(),
            token: "secret".to_string(),
            port: 30001,
        }];
        let relay_task = tokio::spawn(serve(
            tunnel,
            vec![("secret".to_string(), player_listener)],
            members,
            None,
            "127.0.0.1".to_string(),
        ));
        let mut stream = TcpStream::connect(("127.0.0.1", tunnel_port)).await.unwrap();
        stream
            .write_all(b"AETHER-RELAY/1 wrong-guess 25565\n")
            .await
            .unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut line))
            .await
            .expect("answer arrives")
            .unwrap();
        assert_eq!(line.trim(), "ERR");
        relay_task.abort();
    }
    #[tokio::test]
    async fn auto_identity_gets_service_port_and_forwards() {
        let echo_port = start_echo_server().await;
        // Reserve a likely-free base port for the allocation range.
        let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_port = probe.local_addr().unwrap().port();
        drop(probe);
        let tunnel = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let tunnel_port = tunnel.local_addr().unwrap().port();
        let service = ServiceConfig {
            enabled: true,
            start: base_port,
            count: 8,
        };
        let relay_task = tokio::spawn(serve(
            tunnel,
            vec![],
            vec![],
            Some(service),
            "127.0.0.1".to_string(),
        ));
        let established = Arc::new(AtomicUsize::new(0));
        let assigned = Arc::new(std::sync::Mutex::new(None));
        let client = ClientConfig {
            host: "127.0.0.1".to_string(),
            tunnel_port,
            token: String::new(),
            public_port: 0,
            local_port: echo_port,
            auto_identity: Some("identity-abc".to_string()),
        };
        let client_task = tokio::spawn(run_client(
            client,
            established.clone(),
            assigned.clone(),
        ));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let assigned_port = loop {
            if established.load(Ordering::SeqCst) > 0 {
                if let Some(port) = *assigned.lock().unwrap() {
                    break port;
                }
            }
            assert!(tokio::time::Instant::now() < deadline, "service allocation never arrived");
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        assert!(
            (base_port..base_port + 8).contains(&assigned_port),
            "assigned {assigned_port} outside the service range starting {base_port}"
        );
        let mut player = TcpStream::connect(("127.0.0.1", assigned_port)).await.unwrap();
        player.write_all(b"hello auto").await.unwrap();
        let mut buf = [0u8; 10];
        tokio::time::timeout(Duration::from_secs(10), player.read_exact(&mut buf))
            .await
            .expect("echo arrives")
            .unwrap();
        assert_eq!(&buf, b"hello auto");
        client_task.abort();
        relay_task.abort();
    }

}
