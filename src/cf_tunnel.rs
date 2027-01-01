//! Cloudflare Quick Tunnel leg (automatic, no account, no VPS).
//!
//! When `AETHER_CF_TUNNEL=1` is set, the panel spawns one
//! `cloudflared tunnel --url http://127.0.0.1:<port>` quick tunnel per
//! listed server. Quick tunnels give a random `*.trycloudflare.com` HTTPS
//! URL without any Cloudflare account or domain; the connection is purely
//! outbound, so it works behind CGNAT with no router changes at all.
//! Points to a tiny local WebSocket bridge that pipes binary messages to
//! the Minecraft server, and joining players receive the URL inside the
//! usual encrypted signaling (`cf_endpoint`); the guest mod speaks
//! WebSocket natively (JDK `java.net.http`), so guests install nothing.
//!
//! Honest limits (Cloudflare's own docs): quick tunnels are meant for
//! testing/development, have no uptime guarantee, cap concurrent
//! connections (~200 in-flight requests per tunnel), and the hostname
//! changes on every restart. For a stable production hostname a named
//! tunnel on your own domain is the documented path; this leg is the
//! zero-setup automatic variant, raced alongside the direct/e4mc/relay
//! legs — first connection wins, so a Cloudflare hiccup never blocks a
//! join that another leg can carry.
//!
//! `cloudflared` is found next to the panel, on `PATH`, via
//! `AETHER_CF_CLOUDFLARED`, or downloaded once from the official GitHub
//! release into `./.aetherpanel/` (~35 MB, once).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};
use tokio::task::AbortHandle;
use tokio_tungstenite::tungstenite::Message;

const TUNNEL_URL_TIMEOUT: Duration = Duration::from_secs(90);

/// Whether the Cloudflare leg is switched on (`AETHER_CF_TUNNEL=1`).
pub fn enabled_from_env() -> bool {
    parse_flag(std::env::var("AETHER_CF_TUNNEL").ok().as_deref())
}

fn parse_flag(value: Option<&str>) -> bool {
    match value {
        Some(v) => matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes"),
        None => false,
    }
}

fn exe_name() -> &'static str {
    if cfg!(windows) {
        "cloudflared.exe"
    } else {
        "cloudflared"
    }
}

fn asset_name() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("cloudflared-linux-amd64"),
        ("linux", "aarch64") => Some("cloudflared-linux-arm64"),
        ("windows", "x86_64") => Some("cloudflared-windows-amd64.exe"),
        ("windows", "aarch64") => Some("cloudflared-windows-arm64.exe"),
        ("macos", "x86_64") => Some("cloudflared-darwin-amd64"),
        ("macos", "aarch64") => Some("cloudflared-darwin-arm64"),
        _ => None,
    }
}

/// Locates a `cloudflared` binary: explicit env override, next to the
/// panel executable, on `PATH`, the local download cache, or a fresh
/// download from the official GitHub release (once, ~35 MB).
pub async fn ensure_cloudflared() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("AETHER_CF_CLOUDFLARED") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
        tracing::warn!("[cf] AETHER_CF_CLOUDFLARED={} is not a file; ignoring", path.display());
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(exe_name());
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(exe_name());
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let cache = Path::new(".aetherpanel").join(exe_name());
    if cache.is_file() {
        return Some(cache);
    }
    let asset = asset_name()?;
    let url = format!("https://github.com/cloudflare/cloudflared/releases/latest/download/{asset}");
    tracing::info!("[cf] downloading cloudflared once from {url} (about 35 MB)...");
    let bytes = match reqwest::get(&url).await {
        Ok(response) => match response.error_for_status() {
            Ok(response) => match response.bytes().await {
                Ok(bytes) => bytes,
                Err(err) => {
                    tracing::warn!("[cf] cloudflared download failed ({err:#}); Cloudflare leg disabled");
                    return None;
                }
            },
            Err(err) => {
                tracing::warn!("[cf] cloudflared download failed ({err:#}); Cloudflare leg disabled");
                return None;
            }
        },
        Err(err) => {
            tracing::warn!("[cf] cloudflared download failed ({err:#}); Cloudflare leg disabled");
            return None;
        }
    };
    let parent = cache.parent().unwrap_or_else(|| Path::new("."));
    if let Err(err) = tokio::fs::create_dir_all(parent).await {
        tracing::warn!("[cf] cannot create {} ({err:#}); Cloudflare leg disabled", parent.display());
        return None;
    }
    let tmp = cache.with_extension("download");
    if let Err(err) = tokio::fs::write(&tmp, &bytes).await {
        tracing::warn!("[cf] cannot write {} ({err:#}); Cloudflare leg disabled", tmp.display());
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = tokio::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).await;
    }
    if let Err(err) = tokio::fs::rename(&tmp, &cache).await {
        tracing::warn!("[cf] cannot install {} ({err:#}); Cloudflare leg disabled", cache.display());
        return None;
    }
    tracing::info!("[cf] cloudflared downloaded to {}", cache.display());
    Some(cache)
}

/// Extracts the `https://*.trycloudflare.com` URL cloudflared prints in
/// its log banner, e.g. `INF |  https://abc-def.trycloudflare.com |`.
pub fn parse_trycloudflare_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let rest = &line[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '|' || c == '"' || c == '\'')
        .unwrap_or(rest.len());
    let url = rest[..end].trim_end_matches(|c: char| matches!(c, '.' | ',' | ';'));
    if url.contains(".trycloudflare.com") && url.len() > "https://".len() + 4 {
        Some(url.to_string())
    } else {
        None
    }
}

/// One running quick tunnel: the cloudflared child plus the local
/// WebSocket bridge it forwards to. Dropping it kills both.
pub struct QuickTunnel {
    pub url: String,
    child: Child,
    bridge: AbortHandle,
}

impl QuickTunnel {
    pub fn exited(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }

    pub fn kill(&mut self) {
        let _ = self.child.start_kill();
        self.bridge.abort();
    }
}

impl Drop for QuickTunnel {
    fn drop(&mut self) {
        self.bridge.abort();
    }
}

/// Starts the local WebSocket bridge for one Minecraft port, spawns
/// `cloudflared tunnel --url` against it, and waits for the printed
/// trycloudflare URL.
pub async fn start_quick_tunnel(binary: &Path, minecraft_port: u16) -> Result<QuickTunnel> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .context("binding the Cloudflare tunnel bridge")?;
    let ws_port = listener.local_addr().context("bridge address")?.port();
    let bridge = tokio::spawn(serve_ws_bridge(listener, minecraft_port));

    let mut child = Command::new(binary)
        .args(["tunnel", "--url", &format!("http://127.0.0.1:{ws_port}")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("spawning cloudflared")?;

    let (url_tx, url_rx) = tokio::sync::oneshot::channel::<String>();
    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(async move {
            let mut sender = Some(url_tx);
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(url) = parse_trycloudflare_url(&line) {
                    if let Some(sender) = sender.take() {
                        let _ = sender.send(url);
                    }
                }
                tracing::debug!("[cf] {line}");
            }
        });
    }
    if let Some(stdout) = child.stdout.take() {
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::debug!("[cf] {line}");
            }
        });
    }

    match tokio::time::timeout(TUNNEL_URL_TIMEOUT, url_rx).await {
        Ok(Ok(url)) => Ok(QuickTunnel {
            url,
            child,
            bridge: bridge.abort_handle(),
        }),
        Ok(Err(_)) => {
            bridge.abort();
            let _ = child.start_kill();
            bail!("cloudflared exited before printing its tunnel URL")
        }
        Err(_) => {
            bridge.abort();
            let _ = child.start_kill();
            bail!("cloudflared printed no tunnel URL within {TUNNEL_URL_TIMEOUT:?}")
        }
    }
}

/// Accepts WebSocket connections and pipes each one's binary messages
/// to/from the local Minecraft server port.
pub async fn serve_ws_bridge(listener: TcpListener, minecraft_port: u16) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        tokio::spawn(handle_ws_conn(stream, minecraft_port));
    }
}

async fn handle_ws_conn(stream: TcpStream, minecraft_port: u16) {
    let ws = match tokio_tungstenite::accept_async(stream).await {
        Ok(ws) => ws,
        Err(_) => return,
    };
    let mut mc = match TcpStream::connect(("127.0.0.1", minecraft_port)).await {
        Ok(mc) => mc,
        Err(_) => return,
    };
    let (mut ws_tx, mut ws_rx) = ws.split();
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        tokio::select! {
            incoming = ws_rx.next() => {
                match incoming {
                    Some(Ok(Message::Binary(data))) => {
                        if mc.write_all(&data).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if ws_tx.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                }
            }
            read = mc.read(&mut buf) => {
                match read {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let frame = Message::Binary(buf[..n].to_vec().into());
                        if ws_tx.send(frame).await.is_err() {
                            break;
                        }
                    }
                }
            }
        }
    }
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

    #[test]
    fn flag_parsing() {
        assert!(parse_flag(Some("1")));
        assert!(parse_flag(Some("TRUE")));
        assert!(parse_flag(Some(" on ")));
        assert!(!parse_flag(Some("0")));
        assert!(!parse_flag(Some("off")));
        assert!(!parse_flag(None));
    }

    #[test]
    fn parses_trycloudflare_banner_line() {
        let line = "2026-01-01T00:00:00Z INF |  https://quiet-marble-otter.trycloudflare.com  |";
        assert_eq!(
            parse_trycloudflare_url(line).as_deref(),
            Some("https://quiet-marble-otter.trycloudflare.com")
        );
        assert_eq!(parse_trycloudflare_url("no url on this line"), None);
        assert_eq!(parse_trycloudflare_url("see https://example.com/path"), None);
    }

    #[tokio::test]
    async fn ws_bytes_flow_bridge_to_local_echo() {
        let echo_port = echo_server().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_port = listener.local_addr().unwrap().port();
        tokio::spawn(serve_ws_bridge(listener, echo_port));

        let (client, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{ws_port}"))
            .await
            .expect("websocket client connects to the bridge");
        let (mut tx, mut rx) = client.split();
        tx.send(Message::Binary(b"hello cloudflare".to_vec().into()))
            .await
            .unwrap();
        let echoed = tokio::time::timeout(Duration::from_secs(5), rx.next())
            .await
            .expect("echo arrives in time")
            .expect("echo message present")
            .unwrap();
        assert_eq!(echoed, Message::Binary(b"hello cloudflare".to_vec().into()));

        tx.send(Message::Binary(b"second frame".to_vec().into()))
            .await
            .unwrap();
        let echoed = tokio::time::timeout(Duration::from_secs(5), rx.next())
            .await
            .expect("second echo arrives in time")
            .expect("second echo message present")
            .unwrap();
        assert_eq!(echoed, Message::Binary(b"second frame".to_vec().into()));
    }
}
