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
//! v1 limitation: one tunnel forwards to one local Minecraft port (the
//! panel's first listed server). Other servers on the same panel keep
//! publishing their own direct/e4mc addresses as before, and e4mc
//! stays enabled as an automatic fallback everywhere.

use std::collections::{HashMap, VecDeque};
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
}

fn default_bind() -> String {
    "0.0.0.0".to_string()
}

type Pools = Arc<HashMap<String, Arc<AsyncMutex<VecDeque<TcpStream>>>>>;

/// Runs the relay server from its config file. Never returns on
/// success (it serves forever).
pub async fn run_server(config_path: &Path) -> Result<()> {
    let text = tokio::fs::read_to_string(config_path)
        .await
        .with_context(|| format!("reading {}", config_path.display()))?;
    let config: RelayServerConfig = toml::from_str(&text)
        .with_context(|| format!("invalid {}", config_path.display()))?;
    if config.members.is_empty() {
        bail!("relay config has no members");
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
    serve(tunnel, players, config.members).await
}

/// Serves pre-bound listeners forever: the tunnel listener plus one
/// player listener per member (paired with the member's token).
pub async fn serve(
    tunnel: TcpListener,
    players: Vec<(String, TcpListener)>,
    members: Vec<RelayMember>,
) -> Result<()> {
    let by_token: Arc<HashMap<String, RelayMember>> = Arc::new(
        members
            .into_iter()
            .map(|m| (m.token.clone(), m))
            .collect(),
    );
    let pools: Pools = Arc::new(
        by_token
            .keys()
            .map(|token| (token.clone(), Arc::new(AsyncMutex::new(VecDeque::new()))))
            .collect(),
    );

    // Tunnel connections from member panels: authenticate, then park
    // the connection in that member's idle pool.
    {
        let by_token = by_token.clone();
        let pools = pools.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = tunnel.accept().await else {
                    continue;
                };
                let by_token = by_token.clone();
                let pools = pools.clone();
                tokio::spawn(async move {
                    handle_tunnel(stream, by_token, pools).await;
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

async fn handle_tunnel(stream: TcpStream, by_token: Arc<HashMap<String, RelayMember>>, pools: Pools) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let read = tokio::time::timeout(Duration::from_secs(15), reader.read_line(&mut line)).await;
    let token = match read {
        Ok(Ok(_n)) => parse_hello(&line),
        _ => None,
    };
    let known = token.as_ref().and_then(|token| {
        if by_token.contains_key(token) {
            pools.get(token).cloned()
        } else {
            None
        }
    });
    match known {
        Some(queue) => {
            if reader.get_mut().write_all(b"OK\n").await.is_ok() {
                queue.lock().await.push_back(reader.into_inner());
            }
        }
        None => {
            let _ = reader.get_mut().write_all(b"ERR\n").await;
        }
    }
}

/// Parses `AETHER-RELAY/1 <token> <local-port>`; returns the token.
fn parse_hello(line: &str) -> Option<String> {
    let mut parts = line.split_whitespace();
    if parts.next()? != PROTOCOL {
        return None;
    }
    let token = parts.next()?;
    let _local_port: u16 = parts.next()?.parse().ok()?;
    Some(token.to_string())
}

async fn handle_player(player: TcpStream, token: String, pools: Pools) {
    let mut player = player;
    let Some(queue) = pools.get(&token).cloned() else {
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

/// Runs the member-side tunnel pool forever (until aborted). Updates
/// `established` with the number of currently authenticated pooled
/// connections; the watcher publishes the static address while it is
/// above zero.
pub async fn run_client(config: ClientConfig, established: Arc<AtomicUsize>) {
    let mut handles = Vec::new();
    for _ in 0..POOL_CONNECTIONS {
        let config = config.clone();
        let established = established.clone();
        handles.push(tokio::spawn(async move {
            worker(config, established).await;
        }));
    }
    for handle in handles {
        let _ = handle.await;
    }
}

async fn worker(config: ClientConfig, established: Arc<AtomicUsize>) {
    loop {
        let _ = session(&config, &established).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn session(config: &ClientConfig, established: &Arc<AtomicUsize>) -> Result<()> {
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
    let hello = format!("{PROTOCOL} {} {}\n", config.token, config.local_port);
    stream.write_all(hello.as_bytes()).await?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let read = tokio::time::timeout(Duration::from_secs(15), reader.read_line(&mut line)).await;
    match read {
        Ok(Ok(_)) if line.trim() == "OK" => {}
        Ok(Ok(_)) => bail!("relay rejected the token"),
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
    fn hello_parses() {
        assert_eq!(
            parse_hello("AETHER-RELAY/1 secret 25565\n").as_deref(),
            Some("secret")
        );
        assert_eq!(parse_hello("garbage\n"), None);
        assert_eq!(parse_hello("AETHER-RELAY/1 secret notaport\n"), None);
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
        let relay_task = tokio::spawn(serve(tunnel, vec![("secret".to_string(), player_listener)], members));

        let established = Arc::new(AtomicUsize::new(0));
        let client = ClientConfig {
            host: "127.0.0.1".to_string(),
            tunnel_port,
            token: "secret".to_string(),
            public_port,
            local_port: echo_port,
        };
        let client_task = tokio::spawn(run_client(client, established.clone()));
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
}
