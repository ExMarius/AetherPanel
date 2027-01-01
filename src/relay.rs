//! Our own tiny tunnel relay (the "project like playit/e4mc" option).
//!
//! The panel, when `AETHER_RELAY_URL` + `AETHER_RELAY_TOKEN` are set, opens
//! an outbound control connection to a relay server run from this same
//! binary (`aetherpanel --relay-server <listen> <token>`, meant to sit on a
//! cheap/free VPS with a public address). Behind CGNAT this is the leg that
//! always works: the panel dials out, the relay hands each listed server a
//! public port, and joining players receive that endpoint inside the usual
//! encrypted signaling (`tcp_endpoint`) and dial it like a port-forwarded
//! server. Nothing about the guest side changes.
//!
//! Protocol (plain TCP, one line handshake, then raw bytes):
//!   agent -> relay  `AGENT <token> <localPort>\n`
//!   relay -> agent  `PORT <publicPort>\n`
//!   relay -> agent  `OPEN <id>\n`            (a guest arrived)
//!   agent -> relay  `DATA <token> <id>\n`    (new connection, then raw pipe)
//! The agent then pipes that connection to 127.0.0.1:<localPort>.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, Mutex, Notify};

/// A public endpoint handed to joining players.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentEndpoint {
    pub host: String,
    pub port: u16,
}

const FIRST_PUBLIC_PORT: u16 = 20000;
const PUBLIC_PORT_RANGE: u16 = 2000;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const PAIR_TIMEOUT: Duration = Duration::from_secs(15);

/// Reads one `\n`-terminated line byte by byte (never over-reads past it,
/// so the same stream can immediately carry raw piped bytes).
async fn read_line<S>(stream: &mut S, scratch: &mut Vec<u8>) -> Option<String>
where
    S: AsyncReadExt + Unpin,
{
    scratch.clear();
    let mut byte = [0u8; 1];
    loop {
        match stream.read(&mut byte).await {
            Ok(0) => return None,
            Ok(_) => {
                if byte[0] == b'\n' {
                    break;
                }
                if scratch.len() > 256 {
                    return None;
                }
                if byte[0] != b'\r' {
                    scratch.push(byte[0]);
                }
            }
            Err(_) => return None,
        }
    }
    String::from_utf8(scratch.clone()).ok()
}

async fn bridge_bidirectional(one: TcpStream, other: TcpStream) {
    let (mut a_read, mut a_write) = tokio::io::split(one);
    let (mut b_read, mut b_write) = tokio::io::split(other);
    let to_other = async {
        let _ = tokio::io::copy(&mut a_read, &mut b_write).await;
        let _ = b_write.shutdown().await;
    };
    let to_one = async {
        let _ = tokio::io::copy(&mut b_read, &mut a_write).await;
        let _ = a_write.shutdown().await;
    };
    let _ = futures_util::future::join(to_other, to_one).await;
}

// ---------------------------------------------------------------------------
// Relay server.
// ---------------------------------------------------------------------------

struct AgentReg {
    open_tx: mpsc::UnboundedSender<u64>,
    closed: AtomicBool,
    public_port: u16,
}

struct ServerState {
    token: String,
    agents: Mutex<HashMap<(String, u16), Arc<AgentReg>>>,
    pending: Mutex<HashMap<u64, oneshot::Sender<TcpStream>>>,
    next_id: AtomicU64,
}

/// Runs the relay server forever on `listen` (e.g. `0.0.0.0:9000`).
pub async fn run_server(listen: SocketAddr, token: String) -> Result<()> {
    let listener = TcpListener::bind(listen).await?;
    tracing::info!("[relay] listening for agents on {listen}");
    serve(listener, token).await
}

/// Serves agent/guest connections on an already-bound control listener.
pub async fn serve(listener: TcpListener, token: String) -> Result<()> {
    let state = Arc::new(ServerState {
        token,
        agents: Mutex::new(HashMap::new()),
        pending: Mutex::new(HashMap::new()),
        next_id: AtomicU64::new(1),
    });
    loop {
        let (stream, _peer) = listener.accept().await?;
        let state = state.clone();
        tokio::spawn(async move {
            let _ = handle_control(stream, state).await;
        });
    }
}

async fn handle_control(mut stream: TcpStream, state: Arc<ServerState>) {
    let mut scratch = Vec::with_capacity(64);
    let first = match tokio::time::timeout(HANDSHAKE_TIMEOUT, read_line(&mut stream, &mut scratch)).await {
        Ok(Some(line)) => line,
        _ => return,
    };
    if let Some(rest) = first.strip_prefix("DATA ") {
        handle_data(stream, &state, rest).await;
        return;
    }
    let Some(rest) = first.strip_prefix("AGENT ") else {
        return;
    };
    let mut parts = rest.split_whitespace();
    let (Some(agent_token), Some(port_text)) = (parts.next(), parts.next()) else {
        return;
    };
    let Ok(local_port) = port_text.parse::<u16>() else {
        return;
    };
    if agent_token != state.token {
        tracing::warn!("[relay] agent rejected: bad token");
        let _ = stream.write_all(b"ERR unauthorized\n").await;
        return;
    }
    let _ = register_agent(stream, state, agent_token.to_string(), local_port).await;
}

async fn handle_data(stream: TcpStream, state: &ServerState, rest: &str) {
    let mut parts = rest.split_whitespace();
    let (Some(token), Some(id_text)) = (parts.next(), parts.next()) else {
        return;
    };
    if token != state.token {
        return;
    }
    let Ok(id) = id_text.parse::<u64>() else {
        return;
    };
    let sender = state.pending.lock().await.remove(&id);
    if let Some(sender) = sender {
        let _ = sender.send(stream);
    }
}

async fn register_agent(
    stream: TcpStream,
    state: Arc<ServerState>,
    token: String,
    local_port: u16,
) -> Option<()> {
    // Pick a free public port near FIRST_PUBLIC_PORT.
    let start = FIRST_PUBLIC_PORT
        + (state.next_id.fetch_add(1, Ordering::Relaxed) % u64::from(PUBLIC_PORT_RANGE)) as u16;
    let mut listener = None;
    for offset in 0..64u16 {
        let candidate = start.wrapping_add(offset).max(1024);
        match TcpListener::bind(("0.0.0.0", candidate)).await {
            Ok(bound) => {
                listener = Some(bound);
                break;
            }
            Err(_) => continue,
        }
    }
    let listener = match listener {
        Some(l) => l,
        None => TcpListener::bind("0.0.0.0:0").await.ok()?,
    };
    let public_port = listener.local_addr().ok()?.port();

    let (open_tx, mut open_rx) = mpsc::unbounded_channel::<u64>();
    let reg = Arc::new(AgentReg {
        open_tx,
        closed: AtomicBool::new(false),
        public_port,
    });
    let key = (token.clone(), local_port);
    {
        let mut agents = state.agents.lock().await;
        if let Some(previous) = agents.insert(key.clone(), reg.clone()) {
            previous.closed.store(true, Ordering::SeqCst);
        }
    }

    let (mut read_half, mut write_half) = tokio::io::split(stream);
    if write_half
        .write_all(format!("PORT {public_port}\n").as_bytes())
        .await
        .is_err()
    {
        reg.closed.store(true, Ordering::SeqCst);
        state.agents.lock().await.remove(&key);
        return None;
    }
    tracing::info!(
        "[relay] agent registered local port {local_port} -> public port {public_port}"
    );

    // Writer: OPEN notifications to the agent.
    {
        let reg = reg.clone();
        tokio::spawn(async move {
            while let Some(id) = open_rx.recv().await {
                if write_half
                    .write_all(format!("OPEN {id}\n").as_bytes())
                    .await
                    .is_err()
                {
                    break;
                }
            }
            reg.closed.store(true, Ordering::SeqCst);
        });
    }
    // Reader: the agent sends nothing after registering; EOF means it died.
    {
        let state = state.clone();
        let key = key.clone();
        let reg = reg.clone();
        tokio::spawn(async move {
            let mut scratch = Vec::with_capacity(64);
            while read_line(&mut read_half, &mut scratch).await.is_some() {
                // Nothing expected; discard.
            }
            reg.closed.store(true, Ordering::SeqCst);
            let mut agents = state.agents.lock().await;
            if agents.get(&key).is_some_and(|current| Arc::ptr_eq(current, &reg)) {
                agents.remove(&key);
            }
            tracing::info!("[relay] agent for local port {local_port} disconnected");
        });
    }
    // Guest accept loop for this agent's public port.
    tokio::spawn(async move {
        loop {
            if reg.closed.load(Ordering::SeqCst) {
                break;
            }
            let accepted = tokio::time::timeout(Duration::from_millis(250), listener.accept()).await;
            let Ok(Ok((guest, _))) = accepted else {
                continue;
            };
            let id = state.next_id.fetch_add(1, Ordering::Relaxed);
            let (tx, rx) = oneshot::channel::<TcpStream>();
            state.pending.lock().await.insert(id, tx);
            if reg.open_tx.send(id).is_err() {
                state.pending.lock().await.remove(&id);
                break;
            }
            let state = state.clone();
            tokio::spawn(async move {
                let paired = tokio::time::timeout(PAIR_TIMEOUT, rx).await;
                state.pending.lock().await.remove(&id);
                if let Ok(Ok(data)) = paired {
                    bridge_bidirectional(guest, data).await;
                }
            });
        }
    });
    Some(())
}

// ---------------------------------------------------------------------------
// Panel-side agent.
// ---------------------------------------------------------------------------

/// Reads `AETHER_RELAY_URL` (`host:port`, brackets allowed for IPv6) and
/// `AETHER_RELAY_TOKEN`. Returns (control address, guest-facing host, token).
pub fn config_from_env() -> Option<(String, String, String)> {
    let url = std::env::var("AETHER_RELAY_URL").ok()?;
    let url = url.trim().to_string();
    let token = std::env::var("AETHER_RELAY_TOKEN").ok()?;
    if url.is_empty() || token.trim().is_empty() {
        return None;
    }
    let host = if let Some(rest) = url.strip_prefix('[') {
        rest.split(']').next()?.to_string()
    } else {
        url.rsplit_once(':')?.0.to_string()
    };
    if host.is_empty() {
        return None;
    }
    Some((url, host, token))
}

/// Runs one agent registration for `local_port`, reporting the granted
/// endpoint (`Some`) and its loss (`None`) until the task is aborted.
/// Reconnects with backoff on its own.
pub async fn run_agent(
    relay_url: String,
    guest_host: String,
    token: String,
    local_port: u16,
    report: mpsc::UnboundedSender<Option<AgentEndpoint>>,
) {
    let mut backoff = Duration::from_secs(1);
    loop {
        let outcome = run_agent_once(&relay_url, &guest_host, &token, local_port, &report).await;
        if outcome {
            backoff = Duration::from_secs(1);
        }
        let _ = report.send(None);
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

async fn run_agent_once(
    relay_url: &str,
    guest_host: &str,
    token: &str,
    local_port: u16,
    report: &mpsc::UnboundedSender<Option<AgentEndpoint>>,
) -> bool {
    let addr = tokio::net::lookup_host(relay_url)
        .await
        .ok()
        .and_then(|mut addrs| addrs.next());
    let Some(addr) = addr else {
        return false;
    };
    let mut stream = match TcpStream::connect(addr).await {
        Ok(s) => s,
        Err(_) => return false,
    };
    if stream
        .write_all(format!("AGENT {token} {local_port}\n").as_bytes())
        .await
        .is_err()
    {
        return false;
    }
    let mut scratch = Vec::with_capacity(64);
    let greeting = tokio::time::timeout(HANDSHAKE_TIMEOUT, read_line(&mut stream, &mut scratch)).await;
    let Ok(Some(greeting)) = greeting else {
        return false;
    };
    let Some(port_text) = greeting.strip_prefix("PORT ") else {
        tracing::warn!("[relay] agent registration refused: {greeting}");
        return false;
    };
    let Ok(public_port) = port_text.trim().parse::<u16>() else {
        return false;
    };
    let _ = report.send(Some(AgentEndpoint {
        host: guest_host.to_string(),
        port: public_port,
    }));
    tracing::info!("[relay] tunnel online: public port {public_port} -> 127.0.0.1:{local_port}");
    loop {
        let Some(line) = read_line(&mut stream, &mut scratch).await else {
            return true; // Was connected; caller resets backoff then retries.
        };
        let Some(id_text) = line.strip_prefix("OPEN ") else {
            continue;
        };
        let Ok(id) = id_text.trim().parse::<u64>() else {
            continue;
        };
        let token = token.to_string();
        let relay_url = relay_url.to_string();
        tokio::spawn(async move {
            serve_one_guest(relay_url, token, id, local_port).await;
        });
    }
}

async fn serve_one_guest(relay_url: String, token: String, id: u64, local_port: u16) {
    let Some(addr) = tokio::net::lookup_host(&relay_url)
        .await
        .ok()
        .and_then(|mut addrs| addrs.next())
    else {
        return;
    };
    let Ok(mut data) = TcpStream::connect(addr).await else {
        return;
    };
    if data
        .write_all(format!("DATA {token} {id}\n").as_bytes())
        .await
        .is_err()
    {
        return;
    }
    let Ok(local) = TcpStream::connect(("127.0.0.1", local_port)).await else {
        return;
    };
    bridge_bidirectional(data, local).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn echo_server() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let (mut reader, mut writer) = tokio::io::split(stream);
                    let _ = tokio::io::copy(&mut reader, &mut writer).await;
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn guest_bytes_flow_relay_to_local_echo() {
        let echo_port = echo_server().await;
        let control = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let control_addr = control.local_addr().unwrap();
        tokio::spawn(serve(control, "secret".to_string()));

        let (report_tx, mut report_rx) = mpsc::unbounded_channel();
        tokio::spawn(run_agent(
            control_addr.to_string(),
            "127.0.0.1".to_string(),
            "secret".to_string(),
            echo_port,
            report_tx,
        ));
        let endpoint = tokio::time::timeout(Duration::from_secs(5), report_rx.recv())
            .await
            .expect("endpoint reported")
            .expect("channel open")
            .expect("endpoint present");
        assert_eq!(endpoint.host, "127.0.0.1");
        assert!(endpoint.port >= 1024);

        let mut guest = TcpStream::connect(("127.0.0.1", endpoint.port))
            .await
            .expect("guest dials relay public port");
        guest.write_all(b"hello relay").await.unwrap();
        let mut buf = vec![0u8; 11];
        tokio::time::timeout(Duration::from_secs(5), guest.read_exact(&mut buf))
            .await
            .expect("echo arrives")
            .unwrap();
        assert_eq!(buf, b"hello relay");
    }

    #[tokio::test]
    async fn wrong_token_gets_no_endpoint() {
        let echo_port = echo_server().await;
        let control = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let control_addr = control.local_addr().unwrap();
        tokio::spawn(serve(control, "right".to_string()));
        let (report_tx, mut report_rx) = mpsc::unbounded_channel();
        let agent = tokio::spawn(run_agent(
            control_addr.to_string(),
            "127.0.0.1".to_string(),
            "wrong".to_string(),
            echo_port,
            report_tx,
        ));
        // No Some(endpoint) may ever arrive; abort instead of waiting forever.
        let first = tokio::time::timeout(Duration::from_millis(700), report_rx.recv()).await;
        agent.abort();
        assert!(
            !matches!(first, Ok(Some(Some(_)))),
            "bad-token agent must not receive an endpoint"
        );
    }
}
