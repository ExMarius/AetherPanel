//! Public Nostr announcements for community servers.
//!
//! While a server is online, the panel publishes a signed `announce` event to
//! several public relays. The Fabric client reads the same events and lists the
//! server without an invitation code. Each server uses its own ephemeral
//! identity, because the client keys its list by the announcing public key.
//!
//! Announcements are public: anyone who reads the relay can see the address.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt, future::join_all};
use k256::schnorr::SigningKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_tungstenite::{connect_async, tungstenite::Message};

/// Public relays used when `AETHER_NOSTR_RELAYS` is not set.
pub const DEFAULT_RELAYS: &[&str] = &["wss://nos.lol", "wss://relay.damus.io", "wss://relay.primal.net", "wss://relay.snort.social", "wss://relay.nostr.net", "wss://nostr-pub.wellorder.net"];

/// Must match `NostrProtocol.ROOT_TOPIC` in the Fabric client.
const ROOT_TOPIC_SEED: &str = "aetherpanel-community-servers-v1";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const ACK_TIMEOUT: Duration = Duration::from_secs(5);
/// The client validates names to at most 80 characters.
const MAX_NAME_CHARS: usize = 80;

/// Base64url (no padding) SHA-256 of the root seed, as in the Fabric client.
pub fn root_topic() -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(ROOT_TOPIC_SEED.as_bytes()))
}

/// FNV-1a of the topic, mapped to 30000..40000. Matches `NostrProtocol.kindForTopic`.
/// This range is parameterized-replaceable: relays store these events. The
/// ephemeral 20000..30000 range used before is dropped or not stored by many
/// public relays, so announcements published to them never reached clients
/// subscribed to a different relay than the one permissive relay (nos.lol)
/// that happened to store them.
pub fn kind_for_topic(topic: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in topic.bytes() {
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    hash % 10_000 + 30_000
}

/// Relays from `AETHER_NOSTR_RELAYS` (comma-separated `ws://` or `wss://` URLs),
/// or the defaults when the variable is absent or empty.
pub fn relays_from_env() -> Vec<String> {
    match std::env::var("AETHER_NOSTR_RELAYS") {
        Ok(value) if !value.trim().is_empty() => value
            .split(',')
            .map(str::trim)
            .filter(|relay| relay.starts_with("wss://") || relay.starts_with("ws://"))
            .map(str::to_string)
            .collect(),
        _ => DEFAULT_RELAYS.iter().map(|relay| relay.to_string()).collect(),
    }
}

/// Publishing is on by default. `AETHER_NOSTR_PUBLISH=false` turns it off.
pub fn enabled_from_env() -> bool {
    !matches!(
        std::env::var("AETHER_NOSTR_PUBLISH").ok().as_deref().map(str::trim),
        Some("false") | Some("0")
    )
}

/// An ephemeral secp256k1 identity used to sign announcements.
pub struct Identity {
    pub(crate) key: SigningKey,
    pub(crate) pubkey: String,
}

impl Identity {
    /// Rebuilds a stable identity from a saved 32-byte secret.
    pub(crate) fn from_secret(secret: [u8; 32]) -> Result<Self> {
        let key = SigningKey::from_bytes(&secret).map_err(|err| anyhow!("invalid Nostr key: {err}"))?;
        let pubkey = hex(key.verifying_key().to_bytes().as_slice());
        Ok(Self { key, pubkey })
    }

    pub(crate) fn secret_bytes(&self) -> [u8; 32] {
        let bytes = self.key.to_bytes();
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes);
        out
    }

    pub fn generate() -> Result<Self> {
        loop {
            let mut secret = [0u8; 32];
            getrandom::getrandom(&mut secret).context("cannot read OS randomness")?;
            if let Ok(key) = SigningKey::from_bytes(&secret) {
                let pubkey = hex(key.verifying_key().to_bytes().as_slice());
                return Ok(Self { key, pubkey });
            }
        }
    }
}

/// The public `announce` payload: name and status only. No address, port or invitation.
pub(crate) fn announcement_payload(pubkey: &str, session: &str, name: &str) -> Value {
    let name: String = name.chars().take(MAX_NAME_CHARS).collect();
    json!({ "v": 1, "type": "announce", "from": pubkey, "session": session, "name": name })
}

/// The panel's permanent Nostr key, stored as hex in `path` and created on first use.
pub fn load_or_create_identity(path: &std::path::Path) -> Result<Identity> {
    if let Ok(text) = std::fs::read_to_string(path) {
        restrict_existing(path);
        let text = text.trim();
        if text.len() == 64 && text.is_ascii() {
            let mut secret = [0u8; 32];
            for (i, byte) in secret.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).context("invalid panel key")?;
            }
            return Identity::from_secret(secret);
        }
        bail!("invalid panel key file {}", path.display());
    }
    let identity = Identity::generate()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).context("cannot create the panel key folder")?;
    }
    write_secret_file(path, &hex(&identity.secret_bytes()))?;
    Ok(identity)
}

/// Writes the key readable by the current user only (mode 0600 on Unix).
/// On Windows the file is created in the user's profile folder, which NTFS
/// already limits to that user; no extra ACL is set here.
fn write_secret_file(path: &std::path::Path, text: &str) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .context("cannot save the panel key")?;
        file.write_all(text.as_bytes()).context("cannot save the panel key")?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, text).context("cannot save the panel key")?;
    }
    Ok(())
}

/// Tightens an existing key file that other users could read.
fn restrict_existing(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Publishes announcements for one server session.
pub struct Announcer {
    identity: Identity,
    session: String,
    relays: Vec<String>,
}

impl Announcer {
    pub fn new(session: String, relays: Vec<String>, identity: Identity) -> Result<Self> {
        if session.is_empty() || session.len() > 128 {
            bail!("invalid community session");
        }
        if relays.is_empty() {
            bail!("no Nostr relays are configured");
        }
        crate::remote_directory::register_own(&identity.pubkey);
        Ok(Self {
            identity,
            session,
            relays,
        })
    }

    pub fn relay_count(&self) -> usize {
        self.relays.len()
    }

    fn payload(&self, name: &str) -> Value {
        let mut message = announcement_payload(&self.identity.pubkey, &self.session, name);
        // Carry the remote-access key too, so other panels can add this
        // panel as a host from the Community list (no copied host code).
        // It is inside the signed announcement, so it cannot be forged for
        // another announcer. Omitted until remote access has started.
        if let Some(host) = crate::remote_access::host_pubkey() {
            message["host"] = json!(host);
        }
        message
    }

    /// Publishes panel presence: the AetherPanel app itself is open, even
    /// when no Minecraft server is running. `servers` are the panel's
    /// published servers as (name, status), listed even while stopped, so
    /// other panels see them by name. Returns how many relays accepted it.
    pub async fn announce_panel(&self, name: &str, servers: &[(String, String)]) -> Result<usize> {
        let mut message = self.payload(name);
        let items: Vec<Value> = servers
            .iter()
            .take(20)
            .map(|(server_name, status)| json!({"name": server_name, "status": status}))
            .collect();
        message["servers"] = json!(items);
        self.publish(&message.to_string()).await
    }

    /// Publishes an `announce` event. Returns how many relays accepted it.
    pub async fn announce(&self, name: &str, port: u16) -> Result<usize> {
        // The port only selects the local server to read; it is never published.
        let mut message = self.payload(name);
        // Server-list details (players, MOTD, version, latency) are read from the local server.
        match crate::minecraft_status::query(port).await {
            Ok(status) => {
                message["online"] = json!(true);
                message["players"] = json!(status.players);
                message["max"] = json!(status.max);
                message["motd"] = json!(status.motd);
                message["version"] = json!(status.version);
            }
            Err(_) => message["online"] = json!(false),
        }
        self.publish(&message.to_string()).await
    }

    /// Publishes a `bye` event so clients remove the server immediately.
    pub async fn withdraw(&self) -> Result<usize> {
        let content = json!({
            "v": 1,
            "type": "bye",
            "from": self.identity.pubkey,
            "session": self.session,
        })
        .to_string();
        self.publish(&content).await
    }

    async fn publish(&self, content: &str) -> Result<usize> {
        let topic = root_topic();
        let tags = json!([["x", topic]]);
        let created_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .context("system clock is before 1970")?
            .as_secs();
        let event = sign_event(&self.identity, created_at, kind_for_topic(&topic), &tags, content)?;
        let results = join_all(self.relays.iter().map(|relay| send_to_relay(relay, &event))).await;
        let accepted = results.iter().filter(|result| result.is_ok()).count();
        if accepted == 0 {
            let first = results.into_iter().find_map(Result::err);
            return match first {
                Some(err) => Err(err.context("no Nostr relay accepted the community announcement")),
                None => bail!("no Nostr relay accepted the community announcement"),
            };
        }
        Ok(accepted)
    }
}

pub(crate) fn sign_event(identity: &Identity, created_at: u64, kind: u32, tags: &Value, content: &str) -> Result<Value> {
    // Parameterized-replaceable kinds (30000..40000) are only stored and
    // replaced correctly with a "d" tag; give each event its own address.
    let tags = if (30_000..40_000).contains(&kind) {
        let mut tags = tags.clone();
        let has_d = tags.as_array().map(|array| {
            array.iter().any(|tag| {
                tag.as_array()
                    .and_then(|tag| tag.first())
                    .and_then(|value| value.as_str())
                    == Some("d")
            })
        }).unwrap_or(false);
        if !has_d {
            let mut d = [0u8; 8];
            getrandom::getrandom(&mut d).context("cannot read OS randomness")?;
            if let Some(array) = tags.as_array_mut() {
                array.push(json!(["d", hex(&d)]));
            }
        }
        tags
    } else {
        tags.clone()
    };
    // NIP-01: the event id is the SHA-256 of this exact JSON array.
    let canonical = json!([0, identity.pubkey, created_at, kind, &tags, content]).to_string();
    let id: [u8; 32] = Sha256::digest(canonical.as_bytes()).into();
    let mut aux = [0u8; 32];
    getrandom::getrandom(&mut aux).context("cannot read OS randomness")?;
    let signature = identity
        .key
        .sign_raw(&id, &aux)
        .map_err(|err| anyhow!("cannot sign Nostr event: {err}"))?;
    Ok(json!({
        "id": hex(&id),
        "pubkey": identity.pubkey,
        "created_at": created_at,
        "kind": kind,
        "tags": tags,
        "content": content,
        "sig": hex(&signature.to_bytes()),
    }))
}

pub(crate) async fn send_to_relay(relay: &str, event: &Value) -> Result<()> {
    static PROVIDER: std::sync::Once = std::sync::Once::new();
    PROVIDER.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
    let (mut socket, _) = tokio::time::timeout(CONNECT_TIMEOUT, connect_async(relay))
        .await
        .context("relay connection timed out")?
        .with_context(|| format!("cannot connect to {relay}"))?;
    let frame = json!(["EVENT", event]).to_string();
    socket
        .send(Message::Text(frame.into()))
        .await
        .with_context(|| format!("cannot send to {relay}"))?;
    let accepted = tokio::time::timeout(ACK_TIMEOUT, async {
        while let Some(message) = socket.next().await {
            match message {
                Ok(Message::Text(text)) => {
                    let text = text.as_str();
                    if text.contains("\"OK\"") {
                        return text.contains("true");
                    }
                }
                Ok(_) => {}
                Err(_) => return false,
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    let _ = socket.close(None).await;
    if accepted {
        Ok(())
    } else {
        bail!("{relay} did not accept the event")
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::{Identity, kind_for_topic, root_topic, sign_event};
    use serde_json::json;

    #[test]
    fn announcement_has_no_address_or_port() {
        let payload = super::announcement_payload("aa", "session", "Survival");
        assert!(payload.get("address").is_none());
        assert!(payload.get("port").is_none());
        assert_eq!(payload["name"], "Survival");
    }

    #[test]
    fn topic_and_kind_match_the_fabric_client() {
        // Values computed with the same algorithm as NostrProtocol in the Fabric client.
        assert_eq!(root_topic(), "eC8Dzqp8rZDSsX9Ix1z3vTCYUsowqcn_MQeuz3IsrKI");
        assert_eq!(kind_for_topic(&root_topic()), 30342);
    }

    #[test]
    fn signed_event_has_nip01_shape() {
        let identity = Identity::generate().expect("identity");
        let tags = json!([["x", root_topic()]]);
        let event = sign_event(&identity, 1_700_000_000, 30342, &tags, "{}").expect("event");
        assert_eq!(event["id"].as_str().unwrap().len(), 64);
        assert_eq!(event["pubkey"].as_str().unwrap().len(), 64);
        assert_eq!(event["sig"].as_str().unwrap().len(), 128);
        assert_eq!(event["kind"], 30342);
        // Parameterized-replaceable kinds carry a "d" tag so relays store them.
        assert!(event["tags"].as_array().expect("tags").iter().any(|tag| tag[0] == "d"));
    }
}

/// Stable, URL-safe identifier derived from the panel's server path.
/// FNV-1a keeps the value bounded even for long server paths and remains the
/// same for announcement and withdrawal after a restart.
pub fn listing_id(server_id: &str) -> String {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in server_id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}
