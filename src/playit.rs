//! playit.gg integration: a fixed player address with no VPS and no
//! domain of your own.
//!
//! The owner's static relay needs a server with a fixed public IP.
//! When there is none, playit.gg fills the same role as e4mc — an
//! outbound agent anyone can run behind CGNAT — except its tunnel
//! addresses are persistent: `<name>.joinmc.link:<port>` (or another
//! playit domain) never changes unless the tunnel is recreated.
//!
//! How it works here:
//!
//! * The user creates a free account, a TCP tunnel pointing at
//!   `127.0.0.1:<minecraft-port>`, and an agent; playit shows a
//!   per-agent **secret key** (hex) in the dashboard.
//! * The panel downloads the official playit agent binary into its
//!   data directory on first use, writes the secret key into a
//!   `playit.toml` next to it, and runs the agent as a child process.
//!   The agent keeps reconnecting on its own; the panel restarts it
//!   if it exits.
//! * Tunnel addresses are detected by scanning the agent's log output
//!   for playit hostnames. If a build doesn't print them, the user can
//!   paste the address from the playit dashboard into the optional
//!   "manual address" setting, which always wins.
//!
//! Free-tier reality check: 4 TCP tunnels per account. That covers a
//! personal setup easily; community members each use their own free
//! account (like DuckDNS personal), or the owner's VPS relay instead.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Stdio;

const RELEASES_LATEST: &str =
    "https://api.github.com/repos/playit-cloud/playit-agent/releases/latest";
const AGENT_DIR_NAME: &str = "playit";
const MAX_DETECTED: usize = 8;

/// Persisted panel settings for playit (file side).
#[derive(Default, Clone, Copy)]
pub struct FileSettings<'a> {
    pub secret: Option<&'a str>,
    pub address: Option<&'a str>,
}

/// Effective playit settings. Present when a secret key (agent
/// management) and/or a manual address (publishing only) is set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub secret: Option<String>,
    pub address: Option<String>,
}

/// Resolves the effective settings: environment wins over the
/// persisted panel settings, per field.
pub fn resolve(file: FileSettings) -> Option<Settings> {
    let secret = std::env::var("AETHER_PLAYIT_SECRET_KEY").ok();
    let address = std::env::var("AETHER_PLAYIT_ADDRESS").ok();
    let env = FileSettings {
        secret: secret.as_deref(),
        address: address.as_deref(),
    };
    resolve_parts(env, file)
}

fn resolve_parts(env: FileSettings, file: FileSettings) -> Option<Settings> {
    fn first_present<'a>(values: [Option<&'a str>; 2]) -> Option<&'a str> {
        values
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|v| !v.is_empty())
    }
    let secret = first_present([env.secret, file.secret]).map(str::to_string);
    let address = first_present([env.address, file.address]).map(str::to_string);
    if secret.is_none() && address.is_none() {
        return None;
    }
    Some(Settings { secret, address })
}

/// The playit agent directory inside the panel data directory.
pub fn agent_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(AGENT_DIR_NAME)
}

/// Extracts playit tunnel addresses (`<host>.playit.gg[:port]`,
/// `<host>.joinmc.link[:port]`) from one log line.
pub fn extract_addresses(line: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in line.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\'' | '`' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '/'
                    | '\\'
            )
    }) {
        let token = raw.trim_matches(|c| matches!(c, '"' | '\'' | '`' | ',' | ';' | '(' | ')' | '[' | ']'));
        if token.is_empty() {
            continue;
        }
        let lower = token.to_ascii_lowercase();
        let (host, port) = match lower.rsplit_once(':') {
            Some((host, port))
                if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) =>
            {
                (host, Some(port))
            }
            _ => (lower.as_str(), None),
        };
        if host.len() > 253
            || host.starts_with('.')
            || host.contains("..")
            || !(host.ends_with(".playit.gg") || host.ends_with(".joinmc.link"))
        {
            continue;
        }
        if !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        {
            continue;
        }
        let full = match port {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        };
        if !out.contains(&full) {
            out.push(full);
        }
    }
    out
}

fn scan_line(line: &str, found: &Arc<Mutex<Vec<String>>>) {
    let addresses = extract_addresses(line);
    if addresses.is_empty() {
        return;
    }
    let mut guard = found.lock().unwrap();
    for address in addresses {
        if !guard.contains(&address) {
            guard.push(address);
        }
    }
    while guard.len() > MAX_DETECTED {
        guard.remove(0);
    }
}

/// Picks the agent binary asset for this OS/arch from a release's
/// asset names. Pure, so it is unit-testable.
fn select_asset<'a>(names: &[&'a str], os: &str, arch: &str) -> Option<&'a str> {
    let wanted = match (os, arch) {
        ("linux", "x86_64") => "playit-linux-amd64",
        ("linux", "aarch64") => "playit-linux-aarch64",
        ("windows", "x86_64") => "playit-windows-x86_64.exe",
        ("windows", "aarch64") => "playit-windows-aarch64.exe",
        _ => return None,
    };
    names.iter().find(|name| **name == wanted).copied()
}

fn binary_filename() -> &'static str {
    if cfg!(windows) {
        "playit-agent.exe"
    } else {
        "playit-agent"
    }
}

fn http_client() -> Result<reqwest::Client> {
    crate::paper::ensure_crypto_provider();
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(180))
        .build()
        .context("building the playit HTTP client")
}

/// Returns the agent binary path, downloading the official release
/// asset into `dir` on first use. `AETHER_PLAYIT_AGENT` overrides the
/// path (bring-your-own agent install).
async fn ensure_binary(dir: &Path) -> Result<PathBuf> {
    if let Ok(override_path) = std::env::var("AETHER_PLAYIT_AGENT") {
        let path = PathBuf::from(override_path.trim());
        if path.exists() {
            return Ok(path);
        }
        bail!("AETHER_PLAYIT_AGENT points at {} which does not exist", path.display());
    }
    tokio::fs::create_dir_all(dir).await?;
    let binary = dir.join(binary_filename());
    if binary.exists() {
        return Ok(binary);
    }
    let client = http_client()?;
    let meta: Value = client
        .get(RELEASES_LATEST)
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", "AetherPanel")
        .send()
        .await
        .context("querying the playit agent release")?
        .error_for_status()
        .context("playit release query rejected")?
        .json()
        .await
        .context("decoding the playit release metadata")?;
    let assets = meta
        .get("assets")
        .and_then(Value::as_array)
        .context("playit release has no assets")?;
    let names: Vec<String> = assets
        .iter()
        .filter_map(|asset| asset.get("name").and_then(Value::as_str).map(str::to_string))
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let wanted = select_asset(&refs, std::env::consts::OS, std::env::consts::ARCH)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "no playit agent binary for {}/{} in the latest release",
                std::env::consts::OS,
                std::env::consts::ARCH
            )
        })?;
    let url = assets
        .iter()
        .find(|asset| asset.get("name").and_then(Value::as_str) == Some(wanted))
        .and_then(|asset| asset.get("browser_download_url"))
        .and_then(Value::as_str)
        .context("playit agent asset has no download URL")?;
    let bytes = client
        .get(url)
        .send()
        .await
        .context("downloading the playit agent")?
        .error_for_status()
        .context("playit agent download rejected")?
        .bytes()
        .await
        .context("reading the playit agent download")?;
    let tmp = dir.join(".playit-agent.download");
    tokio::fs::write(&tmp, &bytes).await?;
    tokio::fs::rename(&tmp, &binary).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = tokio::fs::metadata(&binary).await?.permissions();
        permissions.set_mode(0o755);
        tokio::fs::set_permissions(&binary, permissions).await?;
    }
    tracing::info!("[playit] agent downloaded to {}", binary.display());
    Ok(binary)
}

/// Runs the playit agent forever (until aborted): downloads it on
/// first use, spawns it with our secret key, scans its logs for
/// tunnel addresses, and restarts it whenever it exits.
pub async fn run_manager(secret: String, dir: PathBuf, found: Arc<Mutex<Vec<String>>>) {
    loop {
        let binary = match ensure_binary(&dir).await {
            Ok(binary) => binary,
            Err(err) => {
                tracing::warn!("[playit] agent unavailable: {err:#} (retrying in 30s)");
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            }
        };
        if let Err(err) =
            run_with_binary(binary.clone(), dir.clone(), secret.clone(), found.clone()).await
        {
            tracing::warn!("[playit] agent run ended: {err:#} (restarting in 5s)");
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

fn spawn_scanner<R>(stream: R, found: Arc<Mutex<Vec<String>>>)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(stream).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            scan_line(&line, &found);
        }
    });
}

async fn run_with_binary(
    binary: PathBuf,
    dir: PathBuf,
    secret: String,
    found: Arc<Mutex<Vec<String>>>,
) -> Result<()> {
    tokio::fs::create_dir_all(&dir).await?;
    // The agent looks for ./playit.toml in its working directory; the
    // bare key as the whole file is one of its supported shapes.
    tokio::fs::write(dir.join("playit.toml"), format!("{}\n", secret.trim())).await?;
    let mut child = tokio::process::Command::new(&binary)
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("starting the playit agent at {}", binary.display()))?;
    if let Some(stdout) = child.stdout.take() {
        spawn_scanner(stdout, found.clone());
    }
    if let Some(stderr) = child.stderr.take() {
        spawn_scanner(stderr, found.clone());
    }
    let status = child.wait().await?;
    bail!("playit agent exited with {status}");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_settings<'a>(secret: Option<&'a str>, address: Option<&'a str>) -> FileSettings<'a> {
        FileSettings { secret, address }
    }

    #[test]
    fn settings_resolve_env_over_file() {
        let none = FileSettings::default();
        assert_eq!(resolve_parts(none, none), None);
        let from_file = resolve_parts(none, file_settings(Some("key1"), None)).unwrap();
        assert_eq!(from_file.secret.as_deref(), Some("key1"));
        assert_eq!(from_file.address, None);
        let mixed = resolve_parts(
            file_settings(None, Some("manual.joinmc.link:25565")),
            file_settings(Some("key1"), None),
        )
        .unwrap();
        assert_eq!(mixed.secret.as_deref(), Some("key1"));
        assert_eq!(mixed.address.as_deref(), Some("manual.joinmc.link:25565"));
        let env_wins = resolve_parts(
            file_settings(Some("envkey"), None),
            file_settings(Some("filekey"), None),
        )
        .unwrap();
        assert_eq!(env_wins.secret.as_deref(), Some("envkey"));
    }

    #[test]
    fn addresses_are_extracted_from_log_lines() {
        assert_eq!(
            extract_addresses("2026-01-01 INFO tunnel salty-fish-42.playit.gg:55123 created"),
            vec!["salty-fish-42.playit.gg:55123".to_string()]
        );
        assert_eq!(
            extract_addresses(r#"address: "ab12-cd34.joinmc.link:25565","#),
            vec!["ab12-cd34.joinmc.link:25565".to_string()]
        );
        assert_eq!(
            extract_addresses("connect to mc.example.playit.gg now"),
            vec!["mc.example.playit.gg".to_string()]
        );
        assert_eq!(
            extract_addresses("visit https://xyz.playit.gg:8443/path for info"),
            vec!["xyz.playit.gg:8443".to_string()]
        );
        assert!(extract_addresses("no tunnels configured yet").is_empty());
        assert!(extract_addresses("playit agent starting up").is_empty());
        assert!(extract_addresses("user@example.playit.gg.evil.test").is_empty());
        assert!(extract_addresses("host.playit.gg:notaport").is_empty());
    }

    #[test]
    fn agent_asset_selection_matches_release_names() {
        let names = [
            "playit-linux-amd64",
            "playit-linux-aarch64",
            "playit-windows-x86_64.exe",
            "playit-windows-x86_64-signed.exe",
            "playit-windows-x86_64.msi",
            "playit-macos-universal.tar.gz",
            "playit_amd64.deb",
        ];
        assert_eq!(select_asset(&names, "linux", "x86_64"), Some("playit-linux-amd64"));
        assert_eq!(
            select_asset(&names, "linux", "aarch64"),
            Some("playit-linux-aarch64")
        );
        assert_eq!(
            select_asset(&names, "windows", "x86_64"),
            Some("playit-windows-x86_64.exe")
        );
        assert_eq!(select_asset(&names, "macos", "x86_64"), None);
        assert_eq!(select_asset(&names, "linux", "riscv64"), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn fake_agent_output_yields_detected_address() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("aetherpanel-playit-test-{}", std::process::id()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let script = dir.join("fake-agent");
        tokio::fs::write(
            &script,
            "#!/bin/sh\necho 'tunnel ready: test-seal-7.joinmc.link:25565'\nsleep 30\n",
        )
        .await
        .unwrap();
        let mut permissions = tokio::fs::metadata(&script).await.unwrap().permissions();
        permissions.set_mode(0o755);
        tokio::fs::set_permissions(&script, permissions).await.unwrap();

        let found = Arc::new(Mutex::new(Vec::new()));
        let task = tokio::spawn(run_with_binary(
            script.clone(),
            dir.clone(),
            "deadbeefcafe".to_string(),
            found.clone(),
        ));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if found.lock().unwrap().iter().any(|a| a == "test-seal-7.joinmc.link:25565") {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "address never detected");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        task.abort();
        // The secret file was written next to the agent.
        let written = tokio::fs::read_to_string(dir.join("playit.toml")).await.unwrap();
        assert_eq!(written.trim(), "deadbeefcafe");
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}
