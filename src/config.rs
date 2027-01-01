//! Local file based configuration. No database: one `config.toml` for the app
//! and one `server.toml` inside every server folder.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::models::{ServerConfig, ServerType};

const APP_DIR_NAME: &str = "AetherPanel";
const CONFIG_FILE: &str = "config.toml";
pub(crate) const SERVER_CONFIG_FILE: &str = "server.toml";

/// Filesystem locations used by the app.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub config_file: PathBuf,
    pub default_servers_dir: PathBuf,
}

impl AppPaths {
    /// Resolve the data folder. `AETHER_DATA_DIR` overrides the OS default.
    pub fn discover() -> Self {
        let data_dir = std::env::var_os("AETHER_DATA_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                ProjectDirs::from("", "", APP_DIR_NAME).map(|dirs| dirs.data_dir().to_path_buf())
            })
            .unwrap_or_else(|| PathBuf::from("aetherpanel-data"));

        Self {
            config_file: data_dir.join(CONFIG_FILE),
            default_servers_dir: data_dir.join("servers"),
            data_dir,
        }
    }

    pub fn ensure(&self) -> Result<()> {
        fs::create_dir_all(&self.data_dir)
            .with_context(|| format!("cannot create data folder {}", self.data_dir.display()))?;
        fs::create_dir_all(&self.default_servers_dir).with_context(|| {
            format!(
                "cannot create default servers folder {}",
                self.default_servers_dir.display()
            )
        })?;
        Ok(())
    }
}

/// App level configuration stored in `config.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppConfig {
    /// Folders of all known servers. Each folder contains a `server.toml`.
    #[serde(default)]
    pub servers: Vec<PathBuf>,
    /// DuckDNS token for the stable DDNS hostname (see ddns.rs). The
    /// `AETHER_DUCKDNS_TOKEN` environment variable overrides this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ddns_token: Option<String>,
    /// DuckDNS subdomain label(s), comma-separated, as entered in the
    /// panel UI. The `AETHER_DUCKDNS_DOMAINS` environment variable
    /// overrides this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ddns_domains: Option<String>,
    /// Owner-operated Cloudflare DDNS (one zone for the whole
    /// community; members only add their subdomain label above).
    /// Env vars override these (see ddns.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cf_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cf_zone_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cf_domain: Option<String>,
    /// Static relay on the owner's VPS (fixed player address that
    /// replaces the rotating e4mc domain). Env vars override these.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_tunnel_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_public_port: Option<u16>,
    /// playit.gg: agent secret key (panel runs the official agent) and
    /// an optional manually pasted tunnel address. Env vars override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playit_secret_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playit_address: Option<String>,
    /// Free AetherPanel tunnel service (owner-operated relays):
    /// enabled by default; `tunnel_relays` overrides the compiled-in
    /// relay endpoints (`host:tunnel-port` entries).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tunnel_relays: Vec<String>,
}

impl AppConfig {
    pub fn load(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(text) => match toml::from_str::<Self>(&text) {
                Ok(config) => config,
                Err(err) => {
                    tracing::warn!("invalid config at {}: {err}", path.display());
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        let text = toml::to_string_pretty(self).context("cannot serialize app config")?;
        fs::write(path, text).with_context(|| format!("cannot write {}", path.display()))?;
        Ok(())
    }

    /// Add a server folder to the list. Returns `true` when it was new.
    pub fn add_server(&mut self, dir: &Path) -> bool {
        if self.servers.iter().any(|known| known == dir) {
            return false;
        }
        self.servers.push(dir.to_path_buf());
        true
    }
}

/// Read `<server folder>/server.toml`.
pub fn load_server_config(dir: &Path) -> Result<ServerConfig> {
    let path = dir.join(SERVER_CONFIG_FILE);
    let text = fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
    let config: ServerConfig =
        toml::from_str(&text).with_context(|| format!("invalid {}", path.display()))?;
    Ok(config)
}

/// Write `<server folder>/server.toml`.
pub fn save_server_config(dir: &Path, config: &ServerConfig) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let path = dir.join(SERVER_CONFIG_FILE);
    let text = toml::to_string_pretty(config).context("cannot serialize server config")?;
    fs::write(&path, text).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(())
}

/// Turn a display name into a safe folder name.
pub fn slugify(name: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = true;

    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
    }

    while slug.ends_with('-') {
        slug.pop();
    }

    if slug.is_empty() {
        "server".to_string()
    } else {
        slug
    }
}

/// Create the base files every Minecraft server needs: accepted EULA and a
/// minimal `server.properties` with the chosen port and MOTD.
pub fn write_base_files(dir: &Path, config: &ServerConfig) -> Result<()> {
    let eula_path = dir.join("eula.txt");
    if !eula_path.exists() {
        fs::write(
            &eula_path,
            "# Accepted automatically by AetherPanel when this server was created.\neula=true\n",
        )
        .with_context(|| format!("cannot write {}", eula_path.display()))?;
    }

    let properties_path = dir.join("server.properties");
    if !properties_path.exists() {
        let motd = config.name.replace(['\n', '\r'], " ");
        let contents = format!(
            "server-port={}\nmotd={}\nmax-players=100\ngamemode=survival\ndifficulty=easy\nonline-mode=true\nlevel-name=world\nview-distance=8\nsimulation-distance=8\nenable-command-block=false\n",
            config.port, motd
        );
        fs::write(&properties_path, contents)
            .with_context(|| format!("cannot write {}", properties_path.display()))?;
    }

    Ok(())
}

/// Default JVM flags for Java 25: ZGC (generational is the only mode since
/// Java 24, so `-XX:+ZGenerational` is obsolete and must not be passed) with
/// pre-touched memory and no GC pauses from explicit System.gc() calls.
pub const ZGC_FLAGS: &[&str] = &[
    "-XX:+UseZGC",
    "-XX:+AlwaysPreTouch",
    "-XX:+DisableExplicitGC",
];

/// JVM flags recommended by Aikar for Minecraft servers (G1GC alternative).
pub const AIKAR_FLAGS: &[&str] = &[
    "-XX:+UseG1GC",
    "-XX:+ParallelRefProcEnabled",
    "-XX:MaxGCPauseMillis=200",
    "-XX:+UnlockExperimentalVMOptions",
    "-XX:+DisableExplicitGC",
    "-XX:+AlwaysPreTouch",
    "-XX:G1NewSizePercent=30",
    "-XX:G1MaxNewSizePercent=40",
    "-XX:G1HeapRegionSize=8M",
    "-XX:G1ReservePercent=20",
    "-XX:G1HeapWastePercent=5",
    "-XX:G1MixedGCCountTarget=4",
    "-XX:InitiatingHeapOccupancyPercent=15",
    "-XX:G1MixedGCLiveThresholdPercent=90",
    "-XX:G1RSetUpdatingPauseTimePercent=5",
    "-XX:SurvivorRatio=32",
    "-XX:+PerfDisableSharedMem",
    "-XX:MaxTenuringThreshold=1",
    "-Dusing.aikars.flags=https://mcflags.emc.gs",
    "-Daikars.new.flags=true",
];

/// Validate and normalise the creation parameters from the dialog.
pub fn build_create_request(
    name: &str,
    ram_mb: u64,
    port: u16,
    base_dir: &str,
    server_type: ServerType,
    aikar_flags: bool,
    java_path: &str,
) -> std::result::Result<crate::models::CreateRequest, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Server name cannot be empty.".to_string());
    }
    if name.chars().count() > 60 {
        return Err("Server name is too long (max 60 characters).".to_string());
    }
    let base = base_dir.trim();
    if base.is_empty() {
        return Err("Choose a folder for the server.".to_string());
    }
    let ram_mb = ram_mb.clamp(256, 1_048_576);
    let java_path = java_path.trim();
    let java_path = if java_path.is_empty() {
        "java".to_string()
    } else {
        java_path.to_string()
    };

    Ok(crate::models::CreateRequest {
        name: name.to_string(),
        ram_mb,
        port: port.clamp(1, 65535),
        base_dir: PathBuf::from(base),
        server_type,
        aikar_flags,
        java_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_basic_names() {
        assert_eq!(slugify("My Paper Server"), "my-paper-server");
        assert_eq!(slugify("  Survival SMP!! "), "survival-smp");
        assert_eq!(slugify("---"), "server");
        assert_eq!(slugify(""), "server");
        assert_eq!(slugify("lobby_2026"), "lobby-2026");
    }

    #[test]
    fn default_runtime_flags_use_zgc() {
        assert!(ZGC_FLAGS.contains(&"-XX:+UseZGC"));
        assert!(!ZGC_FLAGS.contains(&"-XX:+ZGenerational"));
        assert!(ZGC_FLAGS.contains(&"-XX:+AlwaysPreTouch"));
        assert!(ZGC_FLAGS.contains(&"-XX:+DisableExplicitGC"));
        assert!(!ServerConfig::default().aikar_flags);
    }

    #[test]
    fn create_request_validation() {
        assert!(build_create_request(" ", 2048, 25565, "/tmp", ServerType::Basic, true, "java").is_err());
        let req = build_create_request("Test", 10, 0, " /tmp ", ServerType::Paper, true, "  ").unwrap();
        assert_eq!(req.ram_mb, 256);
        assert_eq!(req.port, 1);
        assert_eq!(req.java_path, "java");
        assert_eq!(req.base_dir, PathBuf::from("/tmp"));
    }
}
