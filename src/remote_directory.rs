//! Presence of community servers announced by other AetherPanel installations.
//!
//! A background task per relay subscribes to the same announcement topic that
//! `nostr_publish` writes to. Every `announce` event is checked (event id and
//! BIP-340 signature) before it is accepted. A server stays listed only while
//! it keeps announcing, so a closed or offline panel disappears from the list.

use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use k256::schnorr::{Signature, VerifyingKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_tungstenite::{connect_async, tungstenite::Message};

use crate::nostr_publish::{kind_for_topic, root_topic};

/// Announcements are repeated every 10 seconds; anything older is considered gone.
const ENTRY_TTL: Duration = Duration::from_secs(45);
const RECONNECT_DELAY: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug)]
pub struct RemoteServer {
    pub name: String,
    /// Announcer key (community panel key), as in the signed event.
    pub pubkey: String,
    /// Remote-access key of the announcing panel, when its announcement
    /// carries one. This is who "Adaugă gazda" talks to; without it the
    /// panel cannot be added as a host from the Community list yet.
    pub host: Option<String>,
    /// "Online" / "Starting" / "Offline" for a server entry, empty for a
    /// plain panel entry.
    pub status: String,
    pub seen: Instant,
}

static SERVERS: OnceLock<Mutex<HashMap<String, RemoteServer>>> = OnceLock::new();
static STARTED: OnceLock<()> = OnceLock::new();
static OWN: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();

/// Remembers the keys this panel announces with, so its own servers are not listed as remote.
pub fn register_own(pubkey: &str) {
    OWN.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(pubkey.to_string());
}

fn is_own(pubkey: &str) -> bool {
    OWN.get().is_some_and(|set| {
        set.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(pubkey)
    })
}

fn store() -> &'static Mutex<HashMap<String, RemoteServer>> {
    SERVERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Servers announced within the last 45 seconds, sorted by name.
pub fn online_servers() -> Vec<RemoteServer> {
    let now = Instant::now();
    let Ok(mut map) = store().lock() else {
        return Vec::new();
    };
    map.retain(|_, server| now.duration_since(server.seen) < ENTRY_TTL);
    let mut list: Vec<RemoteServer> = map.values().cloned().collect();
    list.sort_by(|first, second| {
        first
            .name
            .to_lowercase()
            .cmp(&second.name.to_lowercase())
            .then_with(|| first.pubkey.cmp(&second.pubkey))
            .then_with(|| first.status.is_empty().cmp(&second.status.is_empty()))
    });
    // A published server can arrive both from its own announcement and from
    // the panel presence list; keep one row per server.
    list.dedup_by(|next, current| next.pubkey == current.pubkey && next.name == current.name);
    list
}

/// Starts one listener per relay. Calling it again has no effect.
pub fn start(relays: Vec<String>) {
    if STARTED.set(()).is_err() {
        return;
    }
    for relay in relays {
        tokio::spawn(async move {
            loop {
                if let Err(err) = listen(&relay).await {
                    tracing::debug!("presence relay {relay}: {err:#}");
                }
                tokio::time::sleep(RECONNECT_DELAY).await;
            }
        });
    }
}

async fn listen(relay: &str) -> Result<()> {
    let (mut socket, _) = tokio::time::timeout(CONNECT_TIMEOUT, connect_async(relay)).await??;
    let topic = root_topic();
    // No "since" filter: it compares against this machine's clock, and a
    // skewed clock silently filters out every real announcement (seen in
    // the field). The limit + entry TTL bound stale history instead.
    let filter = json!({
        "kinds": [kind_for_topic(&topic)],
        "#x": [topic],
        "limit": 100,
    });
    socket
        .send(Message::Text(json!(["REQ", "aether-presence", filter]).to_string().into()))
        .await?;
    while let Some(message) = socket.next().await {
        if let Message::Text(text) = message? {
            if let Ok(Value::Array(parts)) = serde_json::from_str::<Value>(text.as_str()) {
                if parts.len() >= 3 && parts[0].as_str() == Some("EVENT") {
                    handle_event(&parts[2]);
                }
            }
        }
    }
    Ok(())
}

pub(crate) struct ParsedEvent {
    pub(crate) id: String,
    pub(crate) pubkey: String,
    pub(crate) created_at: Value,
    pub(crate) kind: u64,
    pub(crate) tags: Value,
    pub(crate) content: String,
    pub(crate) sig: String,
}

pub(crate) fn parse_event(value: &Value) -> Option<ParsedEvent> {
    Some(ParsedEvent {
        id: value.get("id")?.as_str()?.to_string(),
        pubkey: value.get("pubkey")?.as_str()?.to_string(),
        created_at: value.get("created_at")?.clone(),
        kind: value.get("kind")?.as_u64()?,
        tags: value.get("tags")?.clone(),
        content: value.get("content")?.as_str()?.to_string(),
        sig: value.get("sig")?.as_str()?.to_string(),
    })
}

fn handle_event(value: &Value) {
    let Some(event) = parse_event(value) else {
        return;
    };
    if is_own(&event.pubkey) {
        return;
    }
    if event.kind != u64::from(kind_for_topic(&root_topic())) || !verify(&event) {
        return;
    }
    let Ok(message) = serde_json::from_str::<Value>(&event.content) else {
        return;
    };
    // The announcing key must be the one named inside the message.
    if message.get("from").and_then(Value::as_str) != Some(event.pubkey.as_str()) {
        return;
    }
    match message.get("type").and_then(Value::as_str) {
        Some("announce") => {
            let Some(server) = announced_server(&message, &event.pubkey) else {
                return;
            };
            let host_for_items = server.host.clone();
            if let Ok(mut map) = store().lock() {
                // One panel key runs several servers: the session tells them apart.
                let session = message.get("session").and_then(Value::as_str).unwrap_or_default();
                map.insert(format!("{}/{}", event.pubkey, session), server);
                // Panel presence also lists the panel's published servers
                // (even stopped ones), one entry per server.
                if let Some(items) = message.get("servers").and_then(Value::as_array) {
                    let prefix = format!("{}/panel:", event.pubkey);
                    let mut keep: Vec<String> = Vec::new();
                    for item in items {
                        let Some(name) = item
                            .get("name")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|name| !name.is_empty() && name.chars().count() <= 80)
                        else {
                            continue;
                        };
                        let digest = Sha256::digest(name.as_bytes());
                        let key = format!("{prefix}{}", hex(&digest[..8]));
                        keep.push(key.clone());
                        map.insert(
                            key,
                            RemoteServer {
                                name: name.to_string(),
                                pubkey: event.pubkey.clone(),
                                host: host_for_items.clone(),
                                status: item
                                    .get("status")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .trim()
                                    .chars()
                                    .take(20)
                                    .collect(),
                                seen: Instant::now(),
                            },
                        );
                    }
                    map.retain(|key, _| !key.starts_with(&prefix) || keep.contains(key));
                }
            }
        }
        Some("bye") => {
            if let Ok(mut map) = store().lock() {
                let session = message.get("session").and_then(Value::as_str).unwrap_or_default();
                map.remove(&format!("{}/{}", event.pubkey, session));
            }
        }
        _ => {}
    }
}

fn announced_server(message: &Value, pubkey: &str) -> Option<RemoteServer> {
    let name = message.get("name")?.as_str()?.trim().to_string();
    let valid_name = !name.is_empty() && name.chars().count() <= 80;
    if !valid_name {
        return None;
    }
    // Announcements are signed by the announcer, so the access key inside
    // is theirs to claim. Accept only a well-formed 32-byte hex key.
    let host = message
        .get("host")
        .and_then(Value::as_str)
        .and_then(|text| decode_hex(text))
        .filter(|bytes| bytes.len() == 32)
        .map(|bytes| hex(&bytes));
    let status = match message.get("online").and_then(Value::as_bool) {
        Some(true) => "Online".to_string(),
        Some(false) => "Offline".to_string(),
        None => String::new(),
    };
    Some(RemoteServer {
        name,
        pubkey: pubkey.to_string(),
        host,
        status,
        seen: Instant::now(),
    })
}

/// Checks the NIP-01 event id and the BIP-340 signature.
pub(crate) fn verify(event: &ParsedEvent) -> bool {
    let canonical = json!([0, event.pubkey, event.created_at, event.kind, event.tags, event.content]).to_string();
    let id: [u8; 32] = Sha256::digest(canonical.as_bytes()).into();
    if hex(&id) != event.id {
        return false;
    }
    let Some(pubkey) = decode_hex(&event.pubkey) else {
        return false;
    };
    let Some(sig_bytes) = decode_hex(&event.sig) else {
        return false;
    };
    let Ok(key) = VerifyingKey::from_bytes(&pubkey) else {
        return false;
    };
    let Ok(signature) = Signature::try_from(sig_bytes.as_slice()) else {
        return false;
    };
    key.verify_raw(&id, &signature).is_ok()
}

pub(crate) fn decode_hex(value: &str) -> Option<Vec<u8>> {
    if value.len() % 2 != 0 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    (0..value.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&value[index..index + 2], 16).ok())
        .collect()
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::{decode_hex, hex};

    #[test]
    fn announced_server_carries_keys() {
        let message = serde_json::json!({
            "name": "Survival",
            "host": "aa".repeat(32),
            "online": true,
        });
        let server = super::announced_server(&message, &"bb".repeat(32)).expect("server");
        assert_eq!(server.status, "Online");
        assert_eq!(server.pubkey, "bb".repeat(32));
        assert_eq!(server.host.as_deref(), Some("aa".repeat(32).as_str()));

        // Old announcements have no host key: still listed, just no requests.
        let old = super::announced_server(&serde_json::json!({ "name": "Survival" }), "bb")
            .expect("server");
        assert_eq!(old.host, None);
    }

    #[test]
    fn hex_round_trip_and_rejects_bad_input() {
        assert_eq!(decode_hex("00ff10"), Some(vec![0x00, 0xff, 0x10]));
        assert_eq!(hex(&[0x00, 0xff, 0x10]), "00ff10");
        assert_eq!(decode_hex("0"), None);
        assert_eq!(decode_hex("zz"), None);
    }
}
