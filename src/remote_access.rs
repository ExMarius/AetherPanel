//! Remote control of this panel's servers, through the same public Nostr relays
//! as the community announcements.
//!
//! The owner of a panel creates an invitation. It holds this panel's public key
//! and a random 32-byte secret for one guest. Requests and replies are encrypted
//! with a key derived from that secret (ChaCha20-Poly1305), so relays only see
//! ciphertext and only the invited guest can read or send messages. Revoking a
//! guest deletes its secret, after which that guest's messages are ignored.
//!
//! Each guest has permissions per server, like Pterodactyl subusers: View
//! (see the server, status and console), Console (send commands) and Power
//! (start, restart, stop, force stop). A server the guest cannot view is not listed.

use std::{
    collections::{HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use futures_util::{SinkExt, StreamExt, future::join_all};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{
    runtime::Handle,
    sync::{mpsc, oneshot},
};
use tokio_tungstenite::{connect_async, tungstenite::Message};

use crate::{
    files, nip44,
    models::{DaemonEvent, ServerConfig, ServerId, ServerStatus, UiCommand},
    nostr_publish::{Identity, kind_for_topic, relays_from_env, send_to_relay, sign_event},
    remote_directory::{decode_hex, hex, parse_event, verify, ParsedEvent},
};

const ACCESS_SEED: &str = "aetherpanel-remote-access-v1";
const INVITE_PREFIX: &str = "APR1.";
/// Friend code: the permanent public key of a panel.
const FRIEND_PREFIX: &str = "APK1.";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const RECONNECT_DELAY: Duration = Duration::from_secs(30);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(25);
/// Requests and replies older than this are not subscribed to.
const LOOKBACK_SECS: u64 = 60;
const SEEN_KEEP: usize = 500;
const LOG_KEEP: usize = 300;
const LOG_SENT: usize = 80;
const LOG_LINE_MAX: usize = 300;
const LINE_MAX: usize = 256;
/// Remote file limits. Replies travel as Nostr events, so they must stay small.
const REMOTE_TEXT_MAX: usize = 40 * 1024;
const REMOTE_LIST_MAX: usize = 300;
const REMOTE_PATH_MAX: usize = 512;

/// What a guest may do on one server. Like Pterodactyl subuser permissions:
/// `View` is always needed to see a server, the others are granted per server.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Perm {
    /// Server list, status and console output (Pterodactyl: websocket.connect).
    View,
    /// Send console commands (Pterodactyl: control.console).
    Console,
    /// Start, restart, stop and force-stop (Pterodactyl: control.start/stop/restart).
    Power,
    /// Browse folders and open text files (Pterodactyl: file.read, file.read-content).
    FilesView,
    /// Create, edit, rename and delete files (Pterodactyl: file.create/update/delete).
    FilesEdit,
}

/// Number of permissions, used for checkbox rows in the UI.
pub const PERM_COUNT: usize = 5;

impl Perm {
    pub const ALL: [Perm; PERM_COUNT] = [
        Perm::View,
        Perm::Console,
        Perm::Power,
        Perm::FilesView,
        Perm::FilesEdit,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::View => "View console",
            Self::Console => "Send commands",
            Self::Power => "Start / stop",
            Self::FilesView => "View files",
            Self::FilesEdit => "Edit files",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::View => "view",
            Self::Console => "console",
            Self::Power => "power",
            Self::FilesView => "files_view",
            Self::FilesEdit => "files_edit",
        }
    }
}

/// Old access level, kept so guests created before per-server permissions still work.
/// It applies to every server.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    View,
    Control,
}

impl Role {
    fn perms(self) -> Vec<Perm> {
        match self {
            Self::View => vec![Perm::View],
            // Old "full control" never included files, so it does not start to now.
            Self::Control => vec![Perm::View, Perm::Console, Perm::Power],
        }
    }
}

/// The permissions a guest has on one server.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub server: ServerId,
    pub perms: Vec<Perm>,
}

/// A person this panel has given access to (host side).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Guest {
    pub id: String,
    pub name: String,
    /// Secret of an old invitation. Empty for friends added with a friend code.
    #[serde(default)]
    pub secret: String,
    #[serde(default)]
    pub grants: Vec<Grant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// Friend's permanent public key (hex). None for old invitations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub friend_key: Option<String>,
    /// Highest request counter accepted from this friend. On disk, so replays fail after a restart.
    #[serde(default)]
    pub last_counter: u64,
    /// Bit i is set when counter `last_counter - i` was accepted. Lets late requests through once.
    #[serde(default)]
    pub seen_mask: u64,
    /// Unix time of the last accepted request from this friend (0 = never). Shown as "connected".
    #[serde(default)]
    pub last_seen: u64,
}

impl Guest {
    /// Sorted, without duplicates. Empty when the guest has no access to the server.
    pub fn perms_for(&self, server: &str) -> Vec<Perm> {
        let mut perms: Vec<Perm> = self
            .grants
            .iter()
            .filter(|grant| grant.server == server)
            .flat_map(|grant| grant.perms.iter().copied())
            .collect();
        if let Some(role) = self.role {
            perms.extend(role.perms());
        }
        perms.sort();
        perms.dedup();
        if perms.is_empty() {
            return perms;
        }
        // Every grant needs View to see the server at all.
        if perms.contains(&Perm::View) { perms } else { Vec::new() }
    }

    pub fn can(&self, server: &str, perm: Perm) -> bool {
        self.perms_for(server).contains(&perm)
    }
}

/// Text a person copies to share the panel's permanent key.
pub fn friend_code(pubkey: &str) -> String {
    format!("{FRIEND_PREFIX}{pubkey}")
}

/// Short, speakable fingerprint of a panel key: the first 8 hex chars,
/// grouped 4-4 and upper-cased (e.g. "A7F3-29C1"). It is not a secret and
/// grants nothing; it only lets two owners compare identities out of band
/// before approving an access request whose display name could be copied.
pub fn fingerprint(pubkey: &str) -> String {
    let clean: String = pubkey
        .chars()
        .filter(|character| character.is_ascii_hexdigit())
        .take(8)
        .collect();
    let clean = clean.to_ascii_uppercase();
    if clean.len() == 8 {
        format!("{}-{}", &clean[..4], &clean[4..])
    } else {
        clean
    }
}

/// Fingerprint of this panel's own key, to tell a host when asked.
pub fn my_fingerprint() -> Option<String> {
    lock(&GUEST)
        .as_ref()
        .map(|guest| fingerprint(&guest.identity.pubkey))
}

/// Reads a friend code and returns the public key in lowercase hex.
pub fn parse_friend_code(code: &str) -> Result<String> {
    let body = code
        .trim()
        .strip_prefix(FRIEND_PREFIX)
        .context("the code must start with APK1.")?;
    let bytes = decode_hex(body).context("the code is damaged")?;
    if bytes.len() != 32 {
        bail!("the code is damaged");
    }
    Ok(hex(&bytes))
}

/// Index of the friend with this permanent key. Unknown or removed keys find nothing.
fn friend_index(guests: &[Guest], pubkey: &str) -> Option<usize> {
    guests.iter().position(|guest| guest.friend_key.as_deref() == Some(pubkey))
}

/// Anti-replay with a window of 64. Requests may arrive out of order (relays, several
/// requests in flight), so a counter is accepted once, if it is not too old. A repeat is refused.
fn accept_counter(guest: &mut Guest, counter: u64) -> bool {
    if counter == 0 {
        return false;
    }
    if counter > guest.last_counter {
        let shift = counter - guest.last_counter;
        guest.seen_mask = if shift >= 64 { 0 } else { guest.seen_mask << shift };
        guest.seen_mask |= 1;
        guest.last_counter = counter;
        return true;
    }
    let behind = guest.last_counter - counter;
    if behind >= 64 {
        return false;
    }
    let bit = 1u64 << behind;
    if guest.seen_mask & bit != 0 {
        return false;
    }
    guest.seen_mask |= bit;
    true
}

/// New friends get View on the chosen servers only; more is ticked later by the host.
fn view_only(servers: Vec<String>) -> Vec<Grant> {
    servers
        .into_iter()
        .map(|server| server.trim().to_string())
        .filter(|server| !server.is_empty())
        .map(|server| Grant { server, perms: vec![Perm::View] })
        .collect()
}

/// Cleans grants from the UI: drops empty ones and duplicate servers, checks ids.
pub fn clean_grants(grants: Vec<Grant>) -> Result<Vec<Grant>> {
    let mut cleaned: Vec<Grant> = Vec::new();
    for grant in grants {
        let server = grant.server.trim().to_string();
        if server.is_empty() || server.len() > 128 {
            bail!("invalid server in the permissions");
        }
        let mut perms = grant.perms;
        if perms.is_empty() || cleaned.iter().any(|item| item.server == server) {
            continue;
        }
        // Like Pterodactyl: any permission on a server also includes seeing it,
        // and editing files also includes viewing them.
        perms.push(Perm::View);
        if perms.contains(&Perm::FilesEdit) {
            perms.push(Perm::FilesView);
        }
        perms.sort();
        perms.dedup();
        cleaned.push(Grant { server, perms });
    }
    if cleaned.is_empty() {
        bail!("choose at least one server and one permission");
    }
    Ok(cleaned)
}

/// A panel another person has shared with us (guest side).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SharedPanel {
    pub label: String,
    pub host: String,
    /// Old invitations only. Empty for hosts added with a host code.
    #[serde(default)]
    pub secret: String,
    /// True for hosts added with a host code: messages use NIP-44 with the host's key.
    #[serde(default)]
    pub key_mode: bool,
    /// Last request counter sent to this host. On disk, so counters never repeat.
    #[serde(default)]
    pub counter: u64,
    /// True after "Cere acces" was sent from Community discovery, until a
    /// server list reply shows the host approved us (or we were added by code).
    #[serde(default)]
    pub access_requested: bool,
}

/// A guest panel asked for access from Community discovery and waits for approval.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AccessRequest {
    /// Requesting panel's permanent public key (hex).
    pub from: String,
    /// Display name the requesting panel sent about its owner.
    pub name: String,
    /// Server name shown in Community, if the request was for one server.
    #[serde(default)]
    pub server_name: String,
    /// Unix time the request was received.
    #[serde(default)]
    pub at: u64,
}

#[derive(Clone, Debug, Default)]
pub struct ServerInfo {
    pub id: String,
    pub name: String,
    pub status: String,
}

/// One row of the remote file browser.
#[derive(Clone, Debug, Default)]
pub struct FileRow {
    pub name: String,
    pub rel: String,
    pub is_dir: bool,
    pub size: u64,
}

/// A text file the guest opened, with the content the host sent.
#[derive(Clone, Debug, Default)]
pub struct OpenFile {
    pub rel: String,
    pub content: String,
}

/// What the guest UI shows for one shared panel.
#[derive(Clone, Debug, Default)]
pub struct View {
    /// Permissions on the open server, as keys: "view", "console", "power", "files_view", "files_edit".
    pub perms: Vec<String>,
    /// Folder shown in the file browser, relative to the server folder ("" is the top).
    pub files_path: String,
    pub files: Vec<FileRow>,
    pub files_truncated: bool,
    /// Text file opened in the editor, if any.
    pub open_file: Option<OpenFile>,
    pub servers: Vec<ServerInfo>,
    pub status: String,
    pub log: Vec<String>,
    pub message: String,
    pub busy: bool,
    /// Round-trip of the last answered request.
    pub rtt_ms: Option<u64>,
    /// How many relays accepted the last request.
    pub relays: usize,
    pub last_ok: Option<Instant>,
    pub last_error: String,
    /// Set when the server stopped or failed without a stop request from this guest.
    pub alert: String,
    prev_status: String,
    expect_stop: bool,
}

#[derive(Default)]
struct HostServer {
    status: Option<ServerStatus>,
    name: String,
    /// Server folder, known as soon as the panel lists the server.
    dir: Option<PathBuf>,
    launch: Option<(PathBuf, ServerConfig)>,
    log: VecDeque<String>,
}

impl HostServer {
    fn status_label(&self) -> &'static str {
        self.status.map_or("Offline", ServerStatus::label)
    }
}

struct HostState {
    identity: Identity,
    store: PathBuf,
    guests: Vec<Guest>,
    pending: Vec<AccessRequest>,
    /// Panel keys blocked from sending new access requests. Blocking a
    /// panel does not change rights it already has; remove those in the
    /// guest list below as usual.
    blocked: Vec<String>,
    servers: HashMap<ServerId, HostServer>,
    seen: VecDeque<String>,
    commands: Option<mpsc::UnboundedSender<UiCommand>>,
    relays: Vec<String>,
    served: u64,
    last_served: Option<Instant>,
}

impl HostState {
    fn server(&mut self, id: &str) -> &mut HostServer {
        self.servers.entry(id.to_string()).or_default()
    }
}

struct GuestState {
    identity: Identity,
    store: PathBuf,
    shared: Vec<SharedPanel>,
    views: HashMap<String, View>,
    pending: HashMap<String, oneshot::Sender<Value>>,
    relays: Vec<String>,
}

static HOST: Mutex<Option<HostState>> = Mutex::new(None);
static GUEST: Mutex<Option<GuestState>> = Mutex::new(None);
static RUNTIME: OnceLock<Handle> = OnceLock::new();

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn access_kind() -> u32 {
    kind_for_topic(&URL_SAFE_NO_PAD.encode(Sha256::digest(ACCESS_SEED.as_bytes())))
}

/// Seconds since a Unix time, for "last seen" text.
pub fn seconds_since(ts: u64) -> u64 {
    now_secs().saturating_sub(ts)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn random_hex(len: usize) -> Result<String> {
    let mut bytes = vec![0u8; len];
    getrandom::getrandom(&mut bytes).context("cannot read OS randomness")?;
    Ok(hex(&bytes))
}

fn clean_label(label: &str) -> String {
    let trimmed: String = label.trim().chars().take(60).collect();
    if trimmed.is_empty() {
        "Prieten".to_string()
    } else {
        trimmed
    }
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let text = serde_json::to_string_pretty(value).context("cannot encode access data")?;
    save_private(path, &text)
}

/// Writes a file only this user can read, where the system supports it.
fn save_private(path: &Path, text: &str) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .with_context(|| format!("cannot write {}", path.display()))?;
        file.write_all(text.as_bytes())
            .with_context(|| format!("cannot write {}", path.display()))
    }
    #[cfg(not(unix))]
    {
        fs::write(path, text).with_context(|| format!("cannot write {}", path.display()))
    }
}

/// Limits the access folder to this user, where the system supports it.
fn restrict_dir(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Journal line for a request that was refused before anyone was known. Only a short key prefix.
fn journal_refused(store: &Path, pubkey: &str, reason: &str) {
    use std::io::Write;
    let line = json!({
        "time": now_secs(),
        "friend": "",
        "key": &pubkey[..pubkey.len().min(8)],
        "action": "",
        "server": "",
        "ok": false,
        "reason": reason,
    })
    .to_string();
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(store.join("journal.jsonl")) {
        let _ = writeln!(file, "{line}");
    }
}

/// Appends one line to the journal: who, what, which server, and whether it worked. No content.
fn journal(store: &Path, guest: &Guest, action: &str, server: &str, ok: bool) {
    use std::io::Write;
    let line = json!({
        "time": now_secs(),
        "friend": guest.name,
        "id": guest.id,
        "action": action,
        "server": server,
        "ok": ok,
    })
    .to_string();
    if let Ok(mut file) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(store.join("journal.jsonl"))
    {
        let _ = writeln!(file, "{line}");
    }
}

fn load_or_create_identity(path: &Path) -> Result<Identity> {
    if let Ok(text) = fs::read_to_string(path) {
        let secret = decode_hex(text.trim())
            .and_then(|bytes| <[u8; 32]>::try_from(bytes.as_slice()).ok())
            .ok_or_else(|| anyhow!("invalid key file {}", path.display()))?;
        return Identity::from_secret(secret);
    }
    let identity = Identity::generate()?;
    save_private(path, &hex(&identity.secret_bytes()))?;
    Ok(identity)
}

/// Encryption key for one guest: SHA-256 of the seed and the shared secret.
fn cipher_for(secret: &str) -> Option<LessSafeKey> {
    let bytes = decode_hex(secret)?;
    if bytes.len() != 32 {
        return None;
    }
    let mut hasher = Sha256::new();
    hasher.update(ACCESS_SEED.as_bytes());
    hasher.update(&bytes);
    let key: [u8; 32] = hasher.finalize().into();
    let unbound = UnboundKey::new(&CHACHA20_POLY1305, &key).ok()?;
    Some(LessSafeKey::new(unbound))
}

/// Encrypts with a random nonce. Output: base64url(nonce || ciphertext || tag).
fn seal(cipher: &LessSafeKey, plain: &[u8]) -> Result<String> {
    let mut nonce = [0u8; 12];
    getrandom::getrandom(&mut nonce).context("cannot read OS randomness")?;
    let mut in_out = plain.to_vec();
    cipher
        .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut in_out)
        .map_err(|_| anyhow!("cannot encrypt the message"))?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&in_out);
    Ok(URL_SAFE_NO_PAD.encode(out))
}

fn open(cipher: &LessSafeKey, text: &str) -> Option<Vec<u8>> {
    let bytes = URL_SAFE_NO_PAD.decode(text).ok()?;
    if bytes.len() < 12 + 16 {
        return None;
    }
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&bytes[..12]);
    let mut in_out = bytes[12..].to_vec();
    let plain = cipher
        .open_in_place(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut in_out)
        .ok()?;
    Some(plain.to_vec())
}

fn has_p_tag(tags: &Value, pubkey: &str) -> bool {
    tags.as_array().is_some_and(|tags| {
        tags.iter().any(|tag| {
            tag.get(0).and_then(Value::as_str) == Some("p")
                && tag.get(1).and_then(Value::as_str) == Some(pubkey)
        })
    })
}

fn event_from_frame(text: &str) -> Option<ParsedEvent> {
    let Ok(Value::Array(parts)) = serde_json::from_str::<Value>(text) else {
        return None;
    };
    if parts.len() < 3 || parts[0].as_str() != Some("EVENT") {
        return None;
    }
    parse_event(&parts[2])
}

async fn publish(relays: &[String], event: &Value) -> usize {
    let results = join_all(relays.iter().map(|relay| send_to_relay(relay, event))).await;
    results.iter().filter(|result| result.is_ok()).count()
}

/// Starts the host listener and the guest reply listener. Call once, from inside the tokio runtime.
pub fn init(data_dir: &Path, commands: mpsc::UnboundedSender<UiCommand>) -> Result<()> {
    let handle = Handle::try_current().context("remote access needs the async runtime")?;
    let _ = RUNTIME.set(handle.clone());

    let store = data_dir.join("access");
    fs::create_dir_all(&store).with_context(|| format!("cannot create {}", store.display()))?;
    restrict_dir(&store);
    // One permanent key per panel: its public key is the friend code.
    let host_identity = load_or_create_identity(&store.join("host.key"))?;
    let guest_identity = load_or_create_identity(&store.join("host.key"))?;
    let relays = relays_from_env();
    let host_pub = host_identity.pubkey.clone();
    let guest_pub = guest_identity.pubkey.clone();

    let guests: Vec<Guest> = read_json(&store.join("guests.json")).unwrap_or_default();
    let pending: Vec<AccessRequest> = read_json(&store.join("pending.json")).unwrap_or_default();
    let blocked: Vec<String> = read_json(&store.join("blocked.json")).unwrap_or_default();
    let shared: Vec<SharedPanel> = read_json(&store.join("shared.json")).unwrap_or_default();
    *lock(&HOST) = Some(HostState {
        identity: host_identity,
        store: store.clone(),
        guests,
        pending,
        blocked,
        servers: HashMap::new(),
        seen: VecDeque::new(),
        commands: Some(commands),
        relays: relays.clone(),
        served: 0,
        last_served: None,
    });
    *lock(&GUEST) = Some(GuestState {
        identity: guest_identity,
        store,
        shared,
        views: HashMap::new(),
        pending: HashMap::new(),
        relays: relays.clone(),
    });

    for relay in relays {
        let host_relay = relay.clone();
        let host_key = host_pub.clone();
        handle.spawn(async move {
            loop {
                if let Err(err) = host_session(&host_relay, &host_key).await {
                    tracing::debug!("remote access host {host_relay}: {err:#}");
                }
                tokio::time::sleep(RECONNECT_DELAY).await;
            }
        });
        let guest_key = guest_pub.clone();
        handle.spawn(async move {
            loop {
                if let Err(err) = guest_session(&relay, &guest_key).await {
                    tracing::debug!("remote access reply listener {relay}: {err:#}");
                }
                tokio::time::sleep(RECONNECT_DELAY).await;
            }
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Hooks called by the panel itself
// ---------------------------------------------------------------------------

/// Keeps the host-side copy of server status and console output up to date.
pub fn observe(event: &DaemonEvent) {
    match event {
        DaemonEvent::Status { id, status } => {
            if let Some(host) = lock(&HOST).as_mut() {
                host.server(id).status = Some(*status);
            }
        }
        DaemonEvent::Log { id, line } => {
            if let Some(host) = lock(&HOST).as_mut() {
                let server = host.server(id);
                server.log.push_back(line.chars().take(LOG_LINE_MAX).collect());
                while server.log.len() > LOG_KEEP {
                    server.log.pop_front();
                }
            }
        }
        _ => {}
    }
}

/// Remembers where a server lives, so a remote start can launch it again.
pub fn note_launch(id: &str, dir: &Path, config: &ServerConfig) {
    if let Some(host) = lock(&HOST).as_mut() {
        let server = host.server(id);
        server.name = config.name.clone();
        server.dir = Some(dir.to_path_buf());
        server.launch = Some((dir.to_path_buf(), config.clone()));
    }
}

/// Keeps the host's server list equal to the panel's: every server the panel
/// lists is known (also while it is offline), removed servers are forgotten.
pub fn sync_servers(servers: &[(ServerId, String, PathBuf)]) {
    if let Some(host) = lock(&HOST).as_mut() {
        host.servers.retain(|id, _| servers.iter().any(|(known, _, _)| known == id));
        for (id, name, dir) in servers {
            let server = host.server(id);
            server.name = name.clone();
            server.dir = Some(dir.clone());
        }
    }
}

// ---------------------------------------------------------------------------
// Host side: guests and invitations
// ---------------------------------------------------------------------------

pub fn guests() -> Vec<Guest> {
    lock(&HOST).as_ref().map(|host| host.guests.clone()).unwrap_or_default()
}

/// Creates a guest with a fresh secret and returns the invitation text.
pub fn create_invite(label: &str, grants: Vec<Grant>) -> Result<String> {
    let grants = clean_grants(grants)?;
    let mut guard = lock(&HOST);
    let host = guard.as_mut().context("the panel is not ready yet")?;
    let secret = random_hex(32)?;
    let name = clean_label(label);
    host.guests.push(Guest {
        id: random_hex(8)?,
        name: name.clone(),
        secret: secret.clone(),
        grants,
        role: None,
        friend_key: None,
        last_counter: 0,
        seen_mask: 0,
        last_seen: 0,
});
    save_json(&host.store.join("guests.json"), &host.guests)?;
    let body = json!({"h": &host.identity.pubkey, "s": &secret, "n": &name}).to_string();
    Ok(format!("{INVITE_PREFIX}{}", URL_SAFE_NO_PAD.encode(body)))
}

/// Adds a guest by permanent public key with exactly the given permissions.
fn add_friend_key(label: &str, key: &str, grants: Vec<Grant>) -> Result<()> {
    let grants = clean_grants(grants)?;
    let mut guard = lock(&HOST);
    let host = guard.as_mut().context("the panel is not ready yet")?;
    if friend_index(&host.guests, key).is_some() {
        bail!("this friend is already added");
    }
    host.guests.push(Guest {
        id: random_hex(8)?,
        name: clean_label(label),
        secret: String::new(),
        grants,
        role: None,
        friend_key: Some(key.to_string()),
        last_counter: 0,
        seen_mask: 0,
        last_seen: 0,
    });
    save_json(&host.store.join("guests.json"), &host.guests)
}

/// Adds a friend by code with exactly the given permissions (at least one server and permission).
pub fn add_friend_grants(label: &str, code: &str, grants: Vec<Grant>) -> Result<()> {
    let key = parse_friend_code(code)?;
    add_friend_key(label, &key, grants)
}

/// Adds a friend by friend code. The friend gets View on the given servers only.
pub fn add_friend(label: &str, code: &str, servers: Vec<String>) -> Result<()> {
    let key = parse_friend_code(code)?;
    add_friend_key(label, &key, view_only(servers))
}

/// Unions permissions per server (used when an access request is approved for
/// a friend already on the list: the new server or permissions are added).
fn merge_grants(existing: Vec<Grant>, extra: Vec<Grant>) -> Vec<Grant> {
    let mut merged = existing;
    for grant in extra {
        if let Some(old) = merged.iter_mut().find(|item| item.server == grant.server) {
            for perm in grant.perms {
                if !old.perms.contains(&perm) {
                    old.perms.push(perm);
                }
            }
        } else {
            merged.push(grant);
        }
    }
    merged
}

/// Access requests received through Community discovery, oldest first.
pub fn pending_requests() -> Vec<AccessRequest> {
    lock(&HOST)
        .as_ref()
        .map(|host| host.pending.clone())
        .unwrap_or_default()
}

/// Approves an access request: the requester becomes (or stays) a friend with
/// at least the given grants, and the request leaves the pending list.
pub fn approve_request(from: &str, server_name: &str, label: &str, grants: Vec<Grant>) -> Result<()> {
    let grants = clean_grants(grants)?;
    let mut guard = lock(&HOST);
    let host = guard.as_mut().context("the panel is not ready yet")?;
    if let Some(index) = friend_index(&host.guests, from) {
        let merged = clean_grants(merge_grants(host.guests[index].grants.clone(), grants))?;
        host.guests[index].grants = merged;
    } else {
        host.guests.push(Guest {
            id: random_hex(8)?,
            name: clean_label(label),
            secret: String::new(),
            grants,
            role: None,
            friend_key: Some(from.to_string()),
            last_counter: 0,
            seen_mask: 0,
            last_seen: 0,
        });
    }
    host.pending
        .retain(|item| !(item.from == from && item.server_name == server_name));
    save_json(&host.store.join("guests.json"), &host.guests)?;
    save_json(&host.store.join("pending.json"), &host.pending)
}

/// Drops an access request without giving access. The panel can ask again.
pub fn reject_request(from: &str, server_name: &str) -> Result<()> {
    let mut guard = lock(&HOST);
    let host = guard.as_mut().context("the panel is not ready yet")?;
    host.pending
        .retain(|item| !(item.from == from && item.server_name == server_name));
    save_json(&host.store.join("pending.json"), &host.pending)
}

/// Drops every pending request from a panel and blocks it from asking again.
pub fn block_request(from: &str) -> Result<()> {
    let mut guard = lock(&HOST);
    let host = guard.as_mut().context("the panel is not ready yet")?;
    host.pending.retain(|item| item.from != from);
    if !host.blocked.iter().any(|item| item == from) {
        host.blocked.push(from.to_string());
    }
    save_json(&host.store.join("pending.json"), &host.pending)?;
    save_json(&host.store.join("blocked.json"), &host.blocked)
}

static INIT_ERROR: Mutex<Option<String>> = Mutex::new(None);

/// Remembers why remote access did not start, so the UI can say so.
pub fn note_init_error(message: String) {
    *INIT_ERROR.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(message);
}

/// Why remote access is not running, if it is not.
pub fn init_error() -> Option<String> {
    INIT_ERROR.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
}

/// This panel's friend code, to give to a friend.
pub fn my_friend_code() -> Option<String> {
    lock(&HOST).as_ref().map(|host| friend_code(&host.identity.pubkey))
}

/// This panel's remote-access public key. Community announcements carry it,
/// so other panels can send an access request without a copied code.
pub fn host_pubkey() -> Option<String> {
    lock(&HOST).as_ref().map(|host| host.identity.pubkey.clone())
}

/// Last lines of the journal, newest last.
pub fn journal_lines(max: usize) -> Vec<String> {
    let store = lock(&HOST).as_ref().map(|host| host.store.clone());
    let Some(store) = store else {
        return Vec::new();
    };
    let text = fs::read_to_string(store.join("journal.jsonl")).unwrap_or_default();
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let start = lines.len().saturating_sub(max);
    lines[start..].to_vec()
}

/// Changes what an existing guest may do. Their invitation stays the same.
/// An empty list removes all access; the guest stays in the list.
pub fn set_grants(id: &str, grants: Vec<Grant>) -> Result<()> {
    let grants = if grants.is_empty() { Vec::new() } else { clean_grants(grants)? };
    let mut guard = lock(&HOST);
    let host = guard.as_mut().context("the panel is not ready yet")?;
    let guest = host.guests.iter_mut().find(|guest| guest.id == id).context("unknown guest")?;
    guest.grants = grants;
    guest.role = None;
    save_json(&host.store.join("guests.json"), &host.guests)
}

/// Removes a guest. Their secret stops working immediately.
pub fn revoke(id: &str) -> Result<()> {
    let mut guard = lock(&HOST);
    let host = guard.as_mut().context("the panel is not ready yet")?;
    host.guests.retain(|guest| guest.id != id);
    save_json(&host.store.join("guests.json"), &host.guests)
}

fn execute(guest: &Guest, request: &Value) -> Value {
    let action = request.get("action").and_then(Value::as_str).unwrap_or("");
    let server = request.get("server").and_then(Value::as_str).unwrap_or("").to_string();
    let failure = |message: &str| json!({"ok": false, "error": message});
    let keys = |perms: &[Perm]| -> Vec<&'static str> { perms.iter().map(|perm| perm.key()).collect() };

    let mut guard = lock(&HOST);
    let Some(host) = guard.as_mut() else {
        return failure("the panel is not ready yet");
    };
    match action {
        "access_request" => {
            // Stored as pending by open_request; no rights come from asking.
            json!({"ok": true, "perms": Vec::<&str>::new(), "message": "access request received"})
        }
        "list" => {
            // Only servers this guest may view. Others are not listed at all.
            let servers: Vec<Value> = host
                .servers
                .iter()
                .filter(|(id, _)| guest.can(id, Perm::View))
                .map(|(id, state)| {
                    let name = if state.name.is_empty() { id } else { &state.name };
                    json!({"id": id, "name": name, "status": state.status_label()})
                })
                .collect();
            json!({"ok": true, "perms": Vec::<&str>::new(), "message": "", "servers": servers})
        }
        "status" => {
            // Same answer for "no access" and "no such server", so ids are not leaked.
            let perms = guest.perms_for(&server);
            if !perms.contains(&Perm::View) {
                return failure("unknown server");
            }
            let Some(state) = host.servers.get(&server) else {
                return failure("unknown server");
            };
            let skip = state.log.len().saturating_sub(LOG_SENT);
            let log: Vec<&String> = state.log.iter().skip(skip).collect();
            json!({
                "ok": true,
                "perms": keys(&perms),
                "message": "",
                "status": state.status_label(),
                "log": log,
            })
        }
        "start" | "restart" | "stop" | "kill" | "say" => {
            let needed = if action == "say" { Perm::Console } else { Perm::Power };
            if !guest.can(&server, needed) {
                return failure("you do not have this permission on this server");
            }
            let Some(state) = host.servers.get(&server) else {
                return failure("unknown server");
            };
            let command = match action {
                "start" => {
                    if matches!(state.status, Some(ServerStatus::Online | ServerStatus::Starting)) {
                        return failure("the server is already running");
                    }
                    let Some((dir, config)) = state.launch.clone() else {
                        return failure("start this server once from the panel first");
                    };
                    UiCommand::Start { id: server.clone(), dir, config }
                }
                "restart" => {
                    let Some((dir, config)) = state.launch.clone() else {
                        return failure("start this server once from the panel first");
                    };
                    UiCommand::Restart { id: server.clone(), dir, config }
                }
                "stop" => UiCommand::Stop { id: server.clone() },
                "kill" => UiCommand::Kill { id: server.clone() },
                _ => {
                    let line = request.get("line").and_then(Value::as_str).unwrap_or("").trim().to_string();
                    let invalid = line.is_empty()
                        || line.chars().count() > LINE_MAX
                        || line.chars().any(|c| c == '\n' || c == '\r');
                    if invalid {
                        return failure("invalid console command");
                    }
                    UiCommand::SendCommand { id: server.clone(), line }
                }
            };
            let Some(sender) = host.commands.clone() else {
                return failure("the panel cannot run commands");
            };
            if sender.send(command).is_err() {
                return failure("the panel cannot run commands");
            }
            json!({"ok": true, "perms": keys(&guest.perms_for(&server)), "message": format!("{action}: sent")})
        }
        _ => failure("unknown action"),
    }
}

fn perm_keys(perms: &[Perm]) -> Vec<&'static str> {
    perms.iter().map(|perm| perm.key()).collect()
}

/// File actions. They touch the disk, so they run async and never hold the host lock
/// across an await. The folder is the one the panel started the server from.
async fn execute_files(guest: &Guest, request: &Value) -> Value {
    let action = request.get("action").and_then(Value::as_str).unwrap_or("");
    let server = request.get("server").and_then(Value::as_str).unwrap_or("").to_string();
    let text = |key: &str| request.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let failure = |message: &str| json!({"ok": false, "error": message});

    let needed = match action {
        "files_list" | "files_read" => Perm::FilesView,
        "files_write" | "files_mkdir" | "files_rename" | "files_delete" => Perm::FilesEdit,
        _ => return failure("unknown action"),
    };
    if !guest.can(&server, needed) {
        return failure("you do not have this permission on this server");
    }
    let path = text("path");
    if path.len() > REMOTE_PATH_MAX {
        return failure("the path is too long");
    }
    let dir = {
        let guard = lock(&HOST);
        let Some(host) = guard.as_ref() else {
            return failure("the panel is not ready yet");
        };
        match host.servers.get(&server).and_then(|state| state.dir.clone()) {
            Some(dir) => dir,
            None => return failure("the panel does not know this server"),
        }
    };

    let outcome: Result<Value> = match action {
        "files_list" => files::list_dir(&dir, &path).await.map(|entries| {
            let rows: Vec<Value> = entries
                .iter()
                .take(REMOTE_LIST_MAX)
                .map(|entry| json!({"name": entry.name, "rel": entry.rel, "dir": entry.is_dir, "size": entry.size}))
                .collect();
            json!({"entries": rows, "truncated": entries.len() > REMOTE_LIST_MAX})
        }),
        "files_read" => read_remote_text(&dir, &path).await.map(|content| json!({"content": content})),
        "files_write" => {
            let content = text("content");
            if content.len() > REMOTE_TEXT_MAX {
                Err(anyhow!("the text is too large to save remotely (max 40 KB)"))
            } else if !files::is_text_file(path.rsplit('/').next().unwrap_or("")) {
                Err(anyhow!("only text files can be edited remotely"))
            } else {
                files::write_text_file(&dir, &path, &content).await.map(|()| json!({}))
            }
        }
        "files_mkdir" => files::create_folder(&dir, &path, &text("name")).await.map(|()| json!({})),
        "files_rename" => files::rename_path(&dir, &path, &text("name")).await.map(|()| json!({})),
        "files_delete" => files::delete_path(&dir, &path).await.map(|()| json!({})),
        _ => Err(anyhow!("unknown action")),
    };
    match outcome {
        Ok(extra) => {
            let mut reply = json!({"ok": true, "perms": perm_keys(&guest.perms_for(&server)), "message": "", "path": path});
            if let (Some(base), Value::Object(extra)) = (reply.as_object_mut(), extra) {
                base.extend(extra);
            }
            reply
        }
        Err(err) => failure(&format!("{err:#}")),
    }
}

async fn read_remote_text(dir: &Path, path: &str) -> Result<String> {
    let name = path.rsplit('/').next().unwrap_or("");
    if !files::is_text_file(name) {
        bail!("only text files can be opened remotely");
    }
    let text = files::read_text_file(dir, path).await?;
    if text.len() > REMOTE_TEXT_MAX {
        bail!("the file is too large to open remotely (max 40 KB)");
    }
    Ok(text)
}

/// Host diagnostics: relays configured, requests answered, time since the last one.
pub fn host_stats() -> Option<(usize, u64, Option<u64>)> {
    lock(&HOST).as_ref().map(|host| {
        (
            host.relays.len(),
            host.served,
            host.last_served.map(|at| at.elapsed().as_secs()),
        )
    })
}

/// Decrypts a request with the first guest key that opens it.
fn open_request(event: &ParsedEvent) -> Option<(Guest, Value)> {
    let mut guard = lock(&HOST);
    let host = guard.as_mut()?;
    if !has_p_tag(&event.tags, &host.identity.pubkey) || host.seen.iter().any(|id| id == &event.id) {
        return None;
    }
    host.seen.push_back(event.id.clone());
    while host.seen.len() > SEEN_KEEP {
        host.seen.pop_front();
    }
    // Friends: the signed event must come from a key on the list. Then decrypt and check the counter.
    if let Some(index) = friend_index(&host.guests, &event.pubkey) {
        let parsed = nip44::conversation_key(&host.identity.secret_bytes(), &event.pubkey)
            .ok()
            .and_then(|conversation| nip44::decrypt(&conversation, &event.content).ok())
            .and_then(|plain| serde_json::from_str::<Value>(&plain).ok());
        let Some(request) = parsed else {
            journal_refused(&host.store, &event.pubkey, "cererea nu a putut fi citită");
            return None;
        };
        let Some(counter) = request.get("ctr").and_then(Value::as_u64) else {
            journal_refused(&host.store, &event.pubkey, "cererea nu are număr");
            return None;
        };
        // A repeated or older request is refused. The counter is saved, so this also holds after a restart.
        if !accept_counter(&mut host.guests[index], counter) {
            journal_refused(&host.store, &event.pubkey, "cerere repetată sau prea veche");
            return None;
        }
        host.guests[index].last_seen = now_secs();
        let _ = save_json(&host.store.join("guests.json"), &host.guests);
        return Some((host.guests[index].clone(), request));
    }
    // Access requests from Community discovery: a panel that is not on the
    // list yet can still ask, signed with its own key. Asking gives no
    // rights; the request waits for the host to approve it (Utilizatori).
    if let Ok(conversation) = nip44::conversation_key(&host.identity.secret_bytes(), &event.pubkey) {
        if let Ok(text) = nip44::decrypt(&conversation, &event.content) {
            if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
                if parsed.get("action").and_then(Value::as_str) == Some("access_request") {
                    if host.blocked.iter().any(|blocked| blocked == &event.pubkey) {
                        journal_refused(&host.store, &event.pubkey, "panou blocat");
                        return None;
                    }
                    let name = clean_label(parsed.get("name").and_then(Value::as_str).unwrap_or(""));
                    let server_name: String = parsed
                        .get("server_name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .chars()
                        .take(80)
                        .collect();
                    let already = host
                        .pending
                        .iter()
                        .any(|item| item.from == event.pubkey && item.server_name == server_name);
                    if !already {
                        while host.pending.len() >= 100 {
                            host.pending.remove(0);
                        }
                        host.pending.push(AccessRequest {
                            from: event.pubkey.clone(),
                            name: name.clone(),
                            server_name,
                            at: now_secs(),
                        });
                        let _ = save_json(&host.store.join("pending.json"), &host.pending);
                    }
                    return Some((
                        Guest {
                            id: String::new(),
                            name,
                            secret: String::new(),
                            grants: Vec::new(),
                            role: None,
                            friend_key: Some(event.pubkey.clone()),
                            last_counter: 0,
                            seen_mask: 0,
                            last_seen: 0,
                        },
                        parsed,
                    ));
                }
            }
        }
    }
    // Old invitations: the shared secret identifies the guest, as before.
    for guest in host.guests.iter().filter(|guest| guest.friend_key.is_none()) {
        let Some(cipher) = cipher_for(&guest.secret) else {
            continue;
        };
        if let Some(plain) = open(&cipher, &event.content) {
            let request: Value = serde_json::from_slice(&plain).ok()?;
            return Some((guest.clone(), request));
        }
    }
    journal_refused(&host.store, &event.pubkey, "cheie necunoscută");
    None
}

async fn handle_request(event: ParsedEvent) {
    if event.kind != u64::from(access_kind()) || !verify(&event) {
        return;
    }
    let Some((guest, request)) = open_request(&event) else {
        return;
    };
    let req_id = request.get("req").and_then(Value::as_str).unwrap_or("").to_string();
    let action = request.get("action").and_then(Value::as_str).unwrap_or("");
    let mut reply = if action.starts_with("files_") {
        execute_files(&guest, &request).await
    } else {
        execute(&guest, &request)
    };
    reply["req"] = json!(req_id);
    let server = request.get("server").and_then(Value::as_str).unwrap_or("").to_string();
    let ok = reply.get("error").is_none();
    if let Some(host) = lock(&HOST).as_mut() {
        host.served += 1;
        host.last_served = Some(Instant::now());
        journal(&host.store, &guest, action, &server, ok);
    }
    // Friends get NIP-44 for their key; old guests keep the old format.
    let content = {
        let guard = lock(&HOST);
        let Some(host) = guard.as_ref() else {
            return;
        };
        match &guest.friend_key {
            Some(_) => nip44::conversation_key(&host.identity.secret_bytes(), &event.pubkey)
                .and_then(|conversation| nip44::encrypt(&reply.to_string(), &conversation)),
            None => match cipher_for(&guest.secret) {
                Some(cipher) => seal(&cipher, reply.to_string().as_bytes()),
                None => return,
            },
        }
    };
    let Ok(content) = content else {
        return;
    };
    let signed = {
        let guard = lock(&HOST);
        let Some(host) = guard.as_ref() else {
            return;
        };
        let tags = json!([["p", event.pubkey]]);
        sign_event(&host.identity, now_secs(), access_kind(), &tags, &content).map(|event| (event, host.relays.clone()))
    };
    if let Ok((signed, relays)) = signed {
        publish(&relays, &signed).await;
    }
}

async fn host_session(relay: &str, host_pub: &str) -> Result<()> {
    let (mut socket, _) = tokio::time::timeout(CONNECT_TIMEOUT, connect_async(relay)).await??;
    let filter = json!({
        "kinds": [access_kind()],
        "#p": [host_pub],
        "since": now_secs().saturating_sub(LOOKBACK_SECS),
    });
    socket
        .send(Message::Text(json!(["REQ", "aether-access-host", filter]).to_string().into()))
        .await?;
    while let Some(message) = socket.next().await {
        if let Message::Text(text) = message? {
            if let Some(event) = event_from_frame(text.as_str()) {
                tokio::spawn(handle_request(event));
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Guest side: shared panels and requests
// ---------------------------------------------------------------------------

pub fn shared_panels() -> Vec<SharedPanel> {
    lock(&GUEST).as_ref().map(|guest| guest.shared.clone()).unwrap_or_default()
}

pub fn view(host: &str) -> View {
    lock(&GUEST)
        .as_ref()
        .and_then(|guest| guest.views.get(host).cloned())
        .unwrap_or_default()
}

/// Adds a panel from an invitation text (`APR1.…`).
pub fn add_shared(invite: &str) -> Result<()> {
    let body = invite
        .trim()
        .strip_prefix(INVITE_PREFIX)
        .context("the invitation must start with APR1.")?;
    let bytes = URL_SAFE_NO_PAD.decode(body).context("the invitation is damaged")?;
    let value: Value = serde_json::from_slice(&bytes).context("the invitation is damaged")?;
    let host = value.get("h").and_then(Value::as_str).unwrap_or("").to_string();
    let secret = value.get("s").and_then(Value::as_str).unwrap_or("").to_string();
    let label = clean_label(value.get("n").and_then(Value::as_str).unwrap_or("Panel"));
    let valid = |text: &str| decode_hex(text).is_some_and(|bytes| bytes.len() == 32);
    if !valid(host.as_str()) || !valid(secret.as_str()) {
        bail!("the invitation has invalid keys");
    }
    let mut guard = lock(&GUEST);
    let guest = guard.as_mut().context("the panel is not ready yet")?;
    guest.shared.retain(|panel| panel.host != host);
    guest.shared.push(SharedPanel { label, host, secret, key_mode: false, counter: 0, access_requested: false });
    save_json(&guest.store.join("shared.json"), &guest.shared)
}

/// Adds a host by its host code. The code is entered once; no secret is needed.
pub fn add_host_code(label: &str, code: &str) -> Result<()> {
    let host = parse_friend_code(code)?;
    let mut guard = lock(&GUEST);
    let guest = guard.as_mut().context("the panel is not ready yet")?;
    guest.shared.retain(|panel| panel.host != host);
    guest.shared.push(SharedPanel {
        label: clean_label(label),
        host,
        secret: String::new(),
        key_mode: true,
        counter: 0,
        access_requested: false,
    });
    save_json(&guest.store.join("shared.json"), &guest.shared)
}

pub fn remove_shared(host: &str) -> Result<()> {
    let mut guard = lock(&GUEST);
    let guest = guard.as_mut().context("the panel is not ready yet")?;
    guest.shared.retain(|panel| panel.host != host);
    guest.views.remove(host);
    save_json(&guest.store.join("shared.json"), &guest.shared)
}

/// Asks a host panel (found in Community) for access, without any copied
/// code. Adds the host on our side if needed and sends one signed
/// `access_request`; the host approves it in its Utilizatori tab. Fire and
/// forget: approval shows up later as normal list/status replies.
pub fn request_access(host: &str, label: &str, server_name: &str, your_name: &str) {
    if !decode_hex(host).is_some_and(|bytes| bytes.len() == 32) {
        return;
    }
    let shared = {
        let mut guard = lock(&GUEST);
        let Some(guest) = guard.as_mut() else {
            return;
        };
        if let Some(panel) = guest.shared.iter_mut().find(|panel| panel.host == host) {
            panel.access_requested = true;
        } else {
            guest.shared.push(SharedPanel {
                label: clean_label(label),
                host: host.to_string(),
                secret: String::new(),
                key_mode: true,
                counter: 0,
                access_requested: true,
            });
        }
        let _ = save_json(&guest.store.join("shared.json"), &guest.shared);
        guest.shared.iter().find(|panel| panel.host == host).cloned()
    };
    let Some(shared) = shared else {
        return;
    };
    let Some(handle) = RUNTIME.get().cloned() else {
        return;
    };
    let server_name: String = server_name.trim().chars().take(80).collect();
    let your_name = your_name.to_string();
    handle.spawn(async move {
        let _ = ask(
            &shared,
            json!({
                "action": "access_request",
                "server": "",
                "server_name": server_name,
                "name": your_name,
            }),
        )
        .await;
    });
}

/// Sends one request to a shared panel in the background. The result lands in `view()`.
/// Polls (`list`, `status`) are skipped while the previous one is still waiting.
pub fn request(host: &str, action: &str, server: &str, line: &str) {
    request_with(host, action, server, json!({"line": line}));
}

/// Like `request`, with extra fields such as `path`, `name` or `content`.
pub fn request_with(host: &str, action: &str, server: &str, extra: Value) {
    let Some(handle) = RUNTIME.get().cloned() else {
        return;
    };
    let shared = {
        let mut guard = lock(&GUEST);
        let Some(guest) = guard.as_mut() else {
            return;
        };
        let Some(shared) = guest.shared.iter().find(|panel| panel.host == host).cloned() else {
            return;
        };
        let view = guest.views.entry(host.to_string()).or_default();
        let is_poll = matches!(action, "list" | "status" | "files_list");
        if is_poll && view.busy {
            return;
        }
        if matches!(action, "stop" | "kill" | "restart") {
            view.expect_stop = true;
        }
        view.busy = true;
        shared
    };
    let mut body = json!({"action": action, "server": server});
    if let (Some(base), Value::Object(extra)) = (body.as_object_mut(), extra) {
        base.extend(extra);
    }
    let started = Instant::now();
    handle.spawn(async move {
        let result = ask(&shared, body).await;
        apply_reply(&shared.host, started.elapsed(), result);
    });
}

/// Returns how many relays accepted the request, and the reply.
async fn ask(shared: &SharedPanel, mut body: Value) -> Result<(usize, Value)> {
    let req_id = random_hex(8)?;
    body["req"] = json!(req_id);
    let (tx, rx) = oneshot::channel();
    let (event, relays) = {
        let mut guard = lock(&GUEST);
        let guest = guard.as_mut().context("the panel is not ready yet")?;
        let content = if shared.key_mode {
            let index = guest
                .shared
                .iter()
                .position(|panel| panel.host == shared.host)
                .context("unknown host")?;
            guest.shared[index].counter += 1;
            body["ctr"] = json!(guest.shared[index].counter);
            let conversation = nip44::conversation_key(&guest.identity.secret_bytes(), &shared.host)?;
            let text = nip44::encrypt(&body.to_string(), &conversation)?;
            // Saved before sending, so a restart never reuses a counter.
            save_json(&guest.store.join("shared.json"), &guest.shared)?;
            text
        } else {
            let cipher = cipher_for(&shared.secret).context("the invitation has invalid keys")?;
            seal(&cipher, body.to_string().as_bytes())?
        };
        let tags = json!([["p", shared.host]]);
        let event = sign_event(&guest.identity, now_secs(), access_kind(), &tags, &content)?;
        guest.pending.insert(req_id.clone(), tx);
        (event, guest.relays.clone())
    };
    let accepted = publish(&relays, &event).await;
    if accepted == 0 {
        forget_pending(&req_id);
        bail!("no relay accepted the request");
    }
    match tokio::time::timeout(REQUEST_TIMEOUT, rx).await {
        Ok(Ok(reply)) => Ok((accepted, reply)),
        Ok(Err(_)) => bail!("the reply was cancelled"),
        Err(_) => {
            forget_pending(&req_id);
            bail!("the panel did not answer. Is it open and online?")
        }
    }
}

/// Clears the crash alert shown for a shared panel.
pub fn dismiss_alert(host: &str) {
    if let Some(guest) = lock(&GUEST).as_mut() {
        guest.views.entry(host.to_string()).or_default().alert.clear();
    }
}

fn forget_pending(req_id: &str) {
    if let Some(guest) = lock(&GUEST).as_mut() {
        guest.pending.remove(req_id);
    }
}

fn parse_file_row(value: &Value) -> Option<FileRow> {
    Some(FileRow {
        name: value.get("name")?.as_str()?.to_string(),
        rel: value.get("rel")?.as_str()?.to_string(),
        is_dir: value.get("dir").and_then(Value::as_bool).unwrap_or(false),
        size: value.get("size").and_then(Value::as_u64).unwrap_or(0),
    })
}

fn parse_server(value: &Value) -> Option<ServerInfo> {
    let id = value.get("id")?.as_str()?.to_string();
    let name = value.get("name").and_then(Value::as_str).unwrap_or(id.as_str()).to_string();
    let status = value.get("status").and_then(Value::as_str).unwrap_or("Offline").to_string();
    Some(ServerInfo { id, name, status })
}

fn apply_reply(host: &str, elapsed: Duration, result: Result<(usize, Value)>) {
    let mut guard = lock(&GUEST);
    let Some(guest) = guard.as_mut() else {
        return;
    };
    let view = guest.views.entry(host.to_string()).or_default();
    view.busy = false;
    match result {
        Err(err) => {
            view.last_error = format!("{err:#}");
            view.message = view.last_error.clone();
        }
        Ok((accepted, reply)) => {
            view.relays = accepted;
            view.rtt_ms = Some(elapsed.as_millis() as u64);
            view.last_ok = Some(Instant::now());
            view.last_error.clear();
            if reply.get("servers").is_some() {
                // A server list came back: the host approved us (or we were
                // added by code), so the request is no longer pending.
                if let Some(panel) = guest.shared.iter_mut().find(|panel| panel.host == host) {
                    panel.access_requested = false;
                }
                let _ = save_json(&guest.store.join("shared.json"), &guest.shared);
            }
            if let Some(perms) = reply.get("perms").and_then(Value::as_array) {
                view.perms = perms.iter().filter_map(|perm| perm.as_str().map(str::to_string)).collect();
            }
            if let Some(entries) = reply.get("entries").and_then(Value::as_array) {
                view.files = entries.iter().filter_map(parse_file_row).collect();
                view.files_truncated = reply.get("truncated").and_then(Value::as_bool) == Some(true);
                if let Some(path) = reply.get("path").and_then(Value::as_str) {
                    view.files_path = path.to_string();
                }
            }
            if let Some(content) = reply.get("content").and_then(Value::as_str) {
                let rel = reply.get("path").and_then(Value::as_str).unwrap_or("").to_string();
                view.open_file = Some(OpenFile { rel, content: content.to_string() });
            }
            if reply.get("ok").and_then(Value::as_bool) == Some(true) {
                if let Some(message) = reply.get("message").and_then(Value::as_str) {
                    view.message = message.to_string();
                }
                if let Some(servers) = reply.get("servers").and_then(Value::as_array) {
                    view.servers = servers.iter().filter_map(parse_server).collect();
                }
                if let Some(status) = reply.get("status").and_then(Value::as_str) {
                    track_status(view, status);
                }
                if let Some(log) = reply.get("log").and_then(Value::as_array) {
                    view.log = log.iter().filter_map(|line| line.as_str().map(str::to_string)).collect();
                }
            } else {
                view.message = reply.get("error").and_then(Value::as_str).unwrap_or("error").to_string();
            }
        }
    }
}

/// Raises an alert when the server goes down without this guest asking for it.
fn track_status(view: &mut View, status: &str) {
    let unexpected = !view.expect_stop;
    if unexpected && view.prev_status == "Online" && status == "Offline" {
        view.alert = "The server stopped unexpectedly.".to_string();
    } else if unexpected && view.prev_status == "Starting" && status == "Offline" {
        view.alert = "The server failed to start.".to_string();
    }
    if status == "Offline" {
        view.expect_stop = false;
    }
    if status == "Online" {
        view.alert.clear();
    }
    view.prev_status = status.to_string();
    view.status = status.to_string();
}

fn on_reply(event: ParsedEvent) {
    if event.kind != u64::from(access_kind()) || !verify(&event) {
        return;
    }
    let mut guard = lock(&GUEST);
    let Some(guest) = guard.as_mut() else {
        return;
    };
    if !has_p_tag(&event.tags, &guest.identity.pubkey) {
        return;
    }
    // Only the host that signed the reply can have produced it.
    let Some(shared) = guest.shared.iter().find(|panel| panel.host == event.pubkey).cloned() else {
        return;
    };
    let plain: Vec<u8> = if shared.key_mode {
        let Ok(conversation) = nip44::conversation_key(&guest.identity.secret_bytes(), &shared.host) else {
            return;
        };
        let Ok(text) = nip44::decrypt(&conversation, &event.content) else {
            return;
        };
        text.into_bytes()
    } else {
        let Some(cipher) = cipher_for(&shared.secret) else {
            return;
        };
        let Some(bytes) = open(&cipher, &event.content) else {
            return;
        };
        bytes
    };
    let Ok(reply) = serde_json::from_slice::<Value>(&plain) else {
        return;
    };
    let Some(req_id) = reply.get("req").and_then(Value::as_str) else {
        return;
    };
    if let Some(tx) = guest.pending.remove(req_id) {
        let _ = tx.send(reply);
    }
}

async fn guest_session(relay: &str, guest_pub: &str) -> Result<()> {
    let (mut socket, _) = tokio::time::timeout(CONNECT_TIMEOUT, connect_async(relay)).await??;
    let filter = json!({
        "kinds": [access_kind()],
        "#p": [guest_pub],
        "since": now_secs().saturating_sub(LOOKBACK_SECS),
    });
    socket
        .send(Message::Text(json!(["REQ", "aether-access-guest", filter]).to_string().into()))
        .await?;
    while let Some(message) = socket.next().await {
        if let Message::Text(text) = message? {
            if let Some(event) = event_from_frame(text.as_str()) {
                on_reply(event);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        Grant, Guest, Perm, Role, accept_counter, clean_grants, cipher_for, fingerprint, friend_code, friend_index, merge_grants,
        open, parse_friend_code, seal, view_only,
    };

    fn friend(key: &str, grants: Vec<Grant>) -> Guest {
        Guest {
            id: "f".into(),
            name: "Friend".into(),
            secret: String::new(),
            grants,
            role: None,
            friend_key: Some(key.into()),
            last_counter: 0,
seen_mask: 0,
last_seen: 0,
        }
    }

    #[test]
    fn sealed_message_opens_only_with_the_same_secret() {
        let secret = "11".repeat(32);
        let other = "22".repeat(32);
        let cipher = cipher_for(&secret).expect("cipher");
        let sealed = seal(&cipher, b"{\"action\":\"status\"}").expect("seal");
        assert_eq!(open(&cipher, &sealed).as_deref(), Some(&b"{\"action\":\"status\"}"[..]));
        let wrong = cipher_for(&other).expect("cipher");
        assert!(open(&wrong, &sealed).is_none());
        assert!(cipher_for("zz").is_none());
    }

    #[test]
    fn perms_are_per_server_and_need_view() {
        let guest = Guest {
            id: "g".into(),
            name: "Ion".into(),
            secret: "33".repeat(32),
            grants: vec![Grant { server: "a".into(), perms: vec![Perm::Console] }],
            role: None,
            friend_key: None,
            last_counter: 0,
            seen_mask: 0,
            last_seen: 0,
};
        // A grant without View still needs View to see the server.
        assert!(guest.perms_for("a").is_empty());
        assert!(!guest.can("b", Perm::View));
        let cleaned = clean_grants(guest.grants.clone()).expect("grants");
        assert_eq!(cleaned[0].perms, vec![Perm::View, Perm::Console]);
    }

    #[test]
    fn old_roles_still_apply_to_every_server() {
        let guest = Guest {
            id: "g".into(),
            name: "Old".into(),
            secret: "44".repeat(32),
            grants: Vec::new(),
            role: Some(Role::Control),
            friend_key: None,
            last_counter: 0,
            seen_mask: 0,
            last_seen: 0,
};
        assert!(guest.can("any", Perm::Power));
        assert!(guest.can("any", Perm::Console));
    }

    #[test]
    fn editing_files_also_means_viewing_them() {
        let cleaned = clean_grants(vec![Grant { server: "a".into(), perms: vec![Perm::FilesEdit] }]).expect("grants");
        assert!(cleaned[0].perms.contains(&Perm::FilesView));
        assert!(cleaned[0].perms.contains(&Perm::View));
        assert!(!cleaned[0].perms.contains(&Perm::Power));
    }

    #[test]
    fn old_full_control_does_not_include_files() {
        let guest = Guest {
            id: "g".into(),
            name: "Old".into(),
            secret: "55".repeat(32),
            grants: Vec::new(),
            role: Some(Role::Control),
            friend_key: None,
            last_counter: 0,
            seen_mask: 0,
            last_seen: 0,
};
        assert!(!guest.can("any", Perm::FilesEdit));
        assert!(!guest.can("any", Perm::FilesView));
    }

    #[test]
    fn unknown_key_is_refused() {
        let guests = vec![friend(&"aa".repeat(32), Vec::new())];
        assert!(friend_index(&guests, &"bb".repeat(32)).is_none());
        assert_eq!(friend_index(&guests, &"aa".repeat(32)), Some(0));
    }

    #[test]
    fn missing_permission_is_refused() {
        let guest = friend(&"aa".repeat(32), vec![Grant { server: "s".into(), perms: vec![Perm::View] }]);
        assert!(guest.can("s", Perm::View));
        assert!(!guest.can("s", Perm::Power));
        assert!(!guest.can("s", Perm::FilesEdit));
    }

    #[test]
    fn revoked_friend_is_refused() {
        let mut guests = vec![friend(&"aa".repeat(32), Vec::new())];
        guests.retain(|guest| guest.id != "f");
        assert!(friend_index(&guests, &"aa".repeat(32)).is_none());
    }

    #[test]
    fn repeated_request_is_refused_even_after_restart() {
        let mut guest = friend(&"aa".repeat(32), Vec::new());
        assert!(accept_counter(&mut guest, 1));
        assert!(!accept_counter(&mut guest, 1));
        // Save and load, as a restart does.
        let text = serde_json::to_string(&vec![guest]).expect("json");
        let mut back: Vec<Guest> = serde_json::from_str(&text).expect("json");
        assert!(!accept_counter(&mut back[0], 1));
        assert!(!accept_counter(&mut back[0], 0));
        assert!(accept_counter(&mut back[0], 2));
    }

    #[test]
    fn late_request_is_accepted_once_but_repeat_is_refused() {
        // Requests can arrive out of order: 5 before 4 is fine, a second copy of either is not.
        let mut guest = friend(&"aa".repeat(32), Vec::new());
        assert!(accept_counter(&mut guest, 5));
        assert!(accept_counter(&mut guest, 6));
        assert!(accept_counter(&mut guest, 4));
        assert!(!accept_counter(&mut guest, 4));
        assert!(!accept_counter(&mut guest, 5));
        assert!(!accept_counter(&mut guest, 6));
        // Too old (outside the window of 64) is refused.
        assert!(accept_counter(&mut guest, 200));
        assert!(!accept_counter(&mut guest, 100));
    }

    #[test]
    fn repeat_after_restart_with_window_is_refused() {
        let mut guest = friend(&"aa".repeat(32), Vec::new());
        assert!(accept_counter(&mut guest, 3));
        assert!(accept_counter(&mut guest, 2));
        let text = serde_json::to_string(&vec![guest]).expect("json");
        let mut back: Vec<Guest> = serde_json::from_str(&text).expect("json");
        assert!(!accept_counter(&mut back[0], 2));
        assert!(!accept_counter(&mut back[0], 3));
        assert!(accept_counter(&mut back[0], 1));
    }

    #[test]
    fn friend_code_round_trips_and_rejects_damage() {
        let key = "cd".repeat(32);
        assert_eq!(parse_friend_code(&friend_code(&key)).expect("code"), key);
        assert!(parse_friend_code("APK1.zz").is_err());
        assert!(parse_friend_code("APR1.whatever").is_err());
    }

    #[test]
    fn merge_unions_permissions_on_same_server() {
        let merged = merge_grants(
            vec![Grant { server: "s".into(), perms: vec![Perm::View] }],
            vec![Grant { server: "s".into(), perms: vec![Perm::Power] }],
        );
        assert_eq!(merged.len(), 1);
        assert!(merged[0].perms.contains(&Perm::View));
        assert!(merged[0].perms.contains(&Perm::Power));
    }

    #[test]
    fn fingerprint_groups_the_first_eight_hex_chars() {
        assert_eq!(fingerprint(&"abcdef0123".repeat(6)), "ABCD-EF01");
        assert_eq!(fingerprint("zz"), "");
    }

    #[test]
    fn new_friend_gets_view_only() {
        let grants = view_only(vec!["a".into(), " ".into()]);
        assert_eq!(grants.len(), 1);
        assert_eq!(grants[0].perms, vec![Perm::View]);
    }

    #[test]
    fn empty_grants_are_refused() {
        assert!(clean_grants(Vec::new()).is_err());
        assert!(clean_grants(vec![Grant { server: "a".into(), perms: Vec::new() }]).is_err());
        assert!(clean_grants(vec![Grant { server: " ".into(), perms: vec![Perm::View] }]).is_err());
    }
}
