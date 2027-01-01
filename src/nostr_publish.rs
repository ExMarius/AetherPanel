//! Public Nostr announcements for community servers.
//!
//! While a server is online, the panel publishes a signed `announce` event to
//! several public relays. The Fabric client reads the same events and lists the
//! server without an invitation code. Each server uses its own ephemeral
//! identity, because the client keys its list by the announcing public key.
//!
//! Announcements are public: anyone who reads the relay can see the address.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt, future::join_all};
use k256::schnorr::SigningKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_tungstenite::{connect_async, tungstenite::Message};

/// Public relays used when `AETHER_NOSTR_RELAYS` is not set.
pub const DEFAULT_RELAYS: &[&str] = &["wss://nos.lol", "wss://relay.damus.io", "wss://relay.primal.net", "wss://relay.snort.social", "wss://relay.nostr.net", "wss://nostr-pub.wellorder.net", "wss://offchain.pub", "wss://nostr.bitcoiner.social"];

/// Must match `NostrProtocol.ROOT_TOPIC` in the Fabric client.
const ROOT_TOPIC_SEED: &str = "aetherpanel-community-servers-v1";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const ACK_TIMEOUT: Duration = Duration::from_secs(5);
/// The client validates names to at most 80 characters.
const MAX_NAME_CHARS: usize = 80;

/// Seconds the system clock is ahead of relay time (negative = behind),
/// measured from a relay's HTTP Date header. Relays reject events whose
/// created_at is too far in the future, so every timestamp we sign goes
/// through [`corrected_now_secs`].
static CLOCK_OFFSET_SECS: AtomicI64 = AtomicI64::new(0);
static CLOCK_LAST_ATTEMPT: Mutex<Option<Instant>> = Mutex::new(None);

/// Relay-corrected unix time (see [`CLOCK_OFFSET_SECS`]).
pub(crate) fn corrected_now_secs() -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    (now + CLOCK_OFFSET_SECS.load(Ordering::Relaxed)).max(0) as u64
}

/// Starts a clock-offset measurement when the last one is over a minute old.
pub(crate) fn refresh_clock_offset_soon() {
    let due = {
        let mut last = CLOCK_LAST_ATTEMPT
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = Instant::now();
        let due = last.is_none_or(|at| now.duration_since(at) >= Duration::from_secs(60));
        if due {
            *last = Some(now);
        }
        due
    };
    if due {
        tokio::spawn(async move {
            refresh_clock_offset().await;
        });
    }
}

async fn refresh_clock_offset() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .build()
    {
        Ok(client) => client,
        Err(_) => return,
    };
    for relay in relays_from_env() {
        let Some(host) = relay
            .strip_prefix("wss://")
            .or_else(|| relay.strip_prefix("ws://"))
        else {
            continue;
        };
        let host = host.split('/').next().unwrap_or(host);
        let url = format!("https://{host}/");
        let before_ms = unix_millis(SystemTime::now());
        let Ok(response) = client.get(&url).send().await else {
            continue;
        };
        let after_ms = unix_millis(SystemTime::now());
        let Some(date) = response.headers().get(reqwest::header::DATE) else {
            continue;
        };
        let Ok(date) = date.to_str() else {
            continue;
        };
        let Some(server_ms) = parse_http_date(date).map(|secs| secs * 1000) else {
            continue;
        };
        let offset = ((server_ms - (before_ms + after_ms) / 2) / 1000) as i64;
        if offset.abs() > 7 * 24 * 3600 {
            continue;
        }
        let previous = CLOCK_OFFSET_SECS.swap(offset, Ordering::Relaxed);
        if offset.abs() >= 2 {
            tracing::info!(
                "clock correction: this machine's clock is {}s {} relay time; Nostr timestamps adjusted by {}s",
                offset.abs(),
                if offset > 0 { "ahead of" } else { "behind" },
                -offset
            );
        } else if previous != 0 {
            tracing::info!("clock correction cleared (offset now {offset}s)");
        }
        return;
    }
}

fn unix_millis(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Parses an HTTP `Date` header ("Wed, 01 Jan 2027 10:37:55 GMT") to unix seconds.
fn parse_http_date(text: &str) -> Option<i64> {
    let mut parts = text.split_whitespace();
    let _weekday = parts.next()?;
    let day: i64 = parts.next()?.parse().ok()?;
    let month = match parts.next()? {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts.next()?.parse().ok()?;
    let mut time = parts.next()?.split(':');
    let hour: i64 = time.next()?.parse().ok()?;
    let minute: i64 = time.next()?.parse().ok()?;
    let second: i64 = time.next()?.parse().ok()?;
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Hinnant's algorithm).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn relay_cooldowns() -> &'static Mutex<HashMap<String, Instant>> {
    static COOLDOWNS: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    COOLDOWNS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// How long this relay asked us to stop publishing, if it did.
pub(crate) fn relay_cooldown_remaining(relay: &str) -> Option<Duration> {
    let mut map = relay_cooldowns()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let until = *map.get(relay)?;
    let now = Instant::now();
    if until > now {
        Some(until - now)
    } else {
        map.remove(relay);
        None
    }
}

/// Learns from a relay rejection: rate-limit/ban replies start a cooldown
/// (honoring the relay's "retry in Ns" when given) instead of being
/// retried instantly into a longer ban; created_at replies trigger a
/// clock-offset re-measurement.
pub(crate) fn note_relay_rejection(relay: &str, reason: &str) {
    let lower = reason.to_lowercase();
    if lower.contains("created_at") {
        refresh_clock_offset_soon();
    }
    if !(lower.contains("rate-limit") || lower.contains("banned") || lower.contains("slow down")) {
        return;
    }
    let seconds = parse_retry_after(reason)
        .unwrap_or(if lower.contains("banned") { 120 } else { 30 })
        .clamp(5, 600);
    let now = Instant::now();
    let until = now + Duration::from_secs(seconds);
    let mut map = relay_cooldowns()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let was_cooling = map.get(relay).is_some_and(|previous| *previous > now);
    if !was_cooling {
        tracing::warn!("nostr relay {relay} paused our publishes for {seconds}s: {reason}");
    }
    let entry = map.entry(relay.to_string()).or_insert(until);
    if until > *entry {
        *entry = until;
    }
}

fn parse_retry_after(reason: &str) -> Option<u64> {
    let at = reason.find("retry in")? + "retry in".len();
    let digits: String = reason[at..]
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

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

    /// Publishes an `announce` event. Returns how many relays accepted it
    /// and a per-relay summary for the panel console.
    pub async fn announce(&self, name: &str, port: u16) -> Result<(usize, String)> {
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
        self.publish_detailed(&message.to_string()).await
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
        Ok(self.publish_detailed(content).await?.0)
    }

    /// Publishes with proof of work and reports which relays accepted.
    /// Acceptance differs per relay (auth, PoW and rate-limit policies);
    /// a bare count hid which relays were refusing announcements.
    async fn publish_detailed(&self, content: &str) -> Result<(usize, String)> {
        refresh_clock_offset_soon();
        let topic = root_topic();
        let tags = json!([["x", topic]]);
        let created_at = corrected_now_secs();
        // Proof-of-work mining is seconds of pure CPU. The panel-presence
        // announcement runs inline in the server manager loop, so mining
        // there stalled command handling (including Start) for seconds
        // every 10s. Mine on a blocking thread instead.
        let identity = Identity::from_secret(self.identity.secret_bytes())
            .context("announcer identity unavailable")?;
        let kind = kind_for_topic(&topic);
        let content_owned = content.to_string();
        let event = tokio::task::spawn_blocking(move || {
            sign_event_pow(&identity, created_at, kind, &tags, &content_owned, 20)
        })
        .await
        .context("announcement signing task failed")??;
        let results = join_all(self.relays.iter().map(|relay| {
            // Copy the reference into each future: moving `event` itself out
            // of the FnMut map closure does not compile.
            let event = &event;
            async move {
                match relay_cooldown_remaining(relay) {
                    // The relay asked us to stop; don't re-connect and hammer it.
                    Some(remaining) => Err(anyhow!(
                        "cooling down after rate limit (retry in {}s)",
                        remaining.as_secs() + 1
                    )),
                    None => send_to_relay(relay, event).await,
                }
            }
        }))
        .await;
        let mut accepted_urls: Vec<String> = Vec::new();
        let mut failures: Vec<String> = Vec::new();
        for (relay, result) in self.relays.iter().zip(results) {
            match result {
                Ok(()) => accepted_urls.push(relay_host(relay)),
                Err(err) => failures.push(format!("{}: {err:#}", relay_host(relay))),
            }
        }
        let accepted = accepted_urls.len();
        if accepted == 0 {
            return Err(anyhow!(failures.join("; ")).context("no Nostr relay accepted the community announcement"));
        }
        let mut summary = format!(
            "accepted: {} | rejected: {}",
            accepted_urls.join(", "),
            failures.join("; ")
        );
        if summary.len() > 300 {
            // truncate() panics off a char boundary; walk back to one.
            let mut cut = 300;
            while !summary.is_char_boundary(cut) {
                cut -= 1;
            }
            summary.truncate(cut);
            summary.push('\u{2026}');
        }
        Ok((accepted, summary))
    }
}

fn relay_host(relay: &str) -> String {
    relay.trim_start_matches("wss://").trim_start_matches("ws://").to_string()
}

fn leading_zero_bits(id: &[u8; 32]) -> u32 {
    let mut bits = 0;
    for byte in id {
        if *byte == 0 {
            bits += 8;
        } else {
            return bits + byte.leading_zeros();
        }
    }
    bits
}

fn ensure_d_tag(tags: &Value, kind: u32) -> Result<Value> {
    if (30_000..40_000).contains(&kind) {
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
        Ok(tags)
    } else {
        Ok(tags.clone())
    }
}

fn finish_sign(identity: &Identity, id: &[u8; 32], created_at: u64, kind: u32, tags: Value, content: &str) -> Result<Value> {
    let mut aux = [0u8; 32];
    getrandom::getrandom(&mut aux).context("cannot read OS randomness")?;
    let signature = identity
        .key
        .sign_raw(id, &aux)
        .map_err(|err| anyhow!("cannot sign Nostr event: {err}"))?;
    Ok(json!({
        "id": hex(id),
        "pubkey": identity.pubkey,
        "created_at": created_at,
        "kind": kind,
        "tags": tags,
        "content": content,
        "sig": hex(&signature.to_bytes()),
    }))
}

/// Signs with NIP-13 proof of work: a ["nonce", counter, difficulty] tag is
/// mined until the event id has at least `difficulty` leading zero bits.
/// Large public relays reject writes from unknown keys without it; that left
/// announcements accepted by only a minority of relays in the field.
pub(crate) fn sign_event_pow(identity: &Identity, created_at: u64, kind: u32, tags: &Value, content: &str, difficulty: u32) -> Result<Value> {
    const MARKER: &str = "aetherMinemarker9f3b";
    let mut tags = ensure_d_tag(tags, kind)?;
    if let Some(array) = tags.as_array_mut() {
        array.push(json!(["nonce", MARKER, difficulty.to_string()]));
    }
    let tags_json = tags.to_string();
    let prefix = format!("[0,\"{}\",{},{},", identity.pubkey, created_at, kind);
    let content_json = serde_json::to_string(content).unwrap_or_else(|_| "\"\"".to_string());
    let (tags_head, tags_tail) = tags_json.split_once(MARKER).expect("nonce marker present in tags");
    let mut counter: u64 = 0;
    let id: [u8; 32] = loop {
        // Hash prefix/head/counter/tail/content parts directly: rebuilding
        // the canonical string per iteration dominated mining cost.
        let mut hasher = Sha256::new();
        hasher.update(prefix.as_bytes());
        hasher.update(tags_head.as_bytes());
        hasher.update(counter.to_string().as_bytes());
        hasher.update(tags_tail.as_bytes());
        hasher.update(b",");
        hasher.update(content_json.as_bytes());
        hasher.update(b"]");
        let digest: [u8; 32] = hasher.finalize().into();
        if leading_zero_bits(&digest) >= difficulty {
            break digest;
        }
        counter += 1;
        if counter > 100_000_000 {
            bail!("proof-of-work mining exceeded iteration cap");
        }
    };
    if let Some(array) = tags.as_array_mut() {
        for tag in array.iter_mut() {
            let is_nonce = tag.as_array()
                .and_then(|tag| tag.get(1))
                .and_then(|value| value.as_str())
                == Some(MARKER);
            if is_nonce {
                if let Some(values) = tag.as_array_mut() {
                    values[1] = json!(counter.to_string());
                }
            }
        }
    }
    finish_sign(identity, &id, created_at, kind, tags, content)
}

pub(crate) fn sign_event(identity: &Identity, created_at: u64, kind: u32, tags: &Value, content: &str) -> Result<Value> {
    // Parameterized-replaceable kinds (30000..40000) are only stored and
    // replaced correctly with a "d" tag; give each event its own address.
    let tags = ensure_d_tag(tags, kind)?;
    // NIP-01: the event id is the SHA-256 of this exact JSON array.
    let canonical = json!([0, identity.pubkey, created_at, kind, &tags, content]).to_string();
    let id: [u8; 32] = Sha256::digest(canonical.as_bytes()).into();
    finish_sign(identity, &id, created_at, kind, tags, content)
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
    let mut rejection = String::new();
    let accepted = tokio::time::timeout(ACK_TIMEOUT, async {
        while let Some(message) = socket.next().await {
            match message {
                Ok(Message::Text(text)) => {
                    let owned = text.to_string();
                    let text = owned.as_str();
                    if text.contains("\"OK\"") {
                        if !text.contains("true") {
                            rejection = text.chars().take(140).collect();
                        }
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
    } else if rejection.is_empty() {
        bail!("{relay} did not accept the event (no reply)")
    } else {
        note_relay_rejection(relay, &rejection);
        bail!("{relay} did not accept the event: {rejection}")
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::{sign_event_pow, Identity, kind_for_topic, root_topic, sign_event};
    use serde_json::json;

    #[test]
    fn http_date_parses_to_unix_seconds() {
        // 2027-01-01T10:37:55Z
        assert_eq!(super::parse_http_date("Fri, 01 Jan 2027 10:37:55 GMT"), Some(1_798_799_875));
        // 1970-01-01T00:00:00Z
        assert_eq!(super::parse_http_date("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(super::parse_http_date("not a date"), None);
    }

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

    #[test]
    fn proof_of_work_event_meets_its_difficulty() {
        let identity = Identity::generate().expect("identity");
        let tags = json!([["x", root_topic()]]);
        let event = sign_event_pow(&identity, 1_700_000_000, 30342, &tags, "{}", 12).expect("event");
        let id_hex = event["id"].as_str().expect("id");
        let bytes: Vec<u8> = (0..id_hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&id_hex[i..i + 2], 16).expect("hex"))
            .collect();
        let zeros: u32 = bytes.iter().take_while(|byte| **byte == 0).count() as u32 * 8
            + bytes.iter().find(|byte| **byte != 0).map(|byte| byte.leading_zeros()).unwrap_or(0);
        assert!(zeros >= 12, "id {id_hex} has only {zeros} leading zero bits");
        assert!(event["tags"].as_array().expect("tags").iter().any(|tag| tag[0] == "nonce" && tag[2] == "12"));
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
