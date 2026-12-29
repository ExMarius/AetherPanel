//! Nostr identity and event signing, matching `NostrProtocol` in the Fabric client.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use k256::schnorr::SigningKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub struct Identity {
    secret: [u8; 32],
    signing: SigningKey,
    pubkey: String,
}

impl Identity {
    pub fn generate() -> Result<Self> {
        loop {
            let secret: [u8; 32] = rand::random();
            if let Ok(signing) = SigningKey::from_bytes(&secret) {
                let pubkey = hex(signing.verifying_key().to_bytes().as_slice());
                return Ok(Self { secret, signing, pubkey });
            }
        }
    }

    pub fn secret(&self) -> [u8; 32] {
        self.secret
    }

    pub fn pubkey(&self) -> &str {
        &self.pubkey
    }
}

/// `NostrProtocol.selfTopic(publicKey)`: base64url SHA-256 of the seeded string.
pub fn self_topic(pubkey: &str) -> String {
    let seed = format!("aetherpanel-self-v1:{pubkey}");
    URL_SAFE_NO_PAD.encode(Sha256::digest(seed.as_bytes()))
}

/// Same FNV-1a mapping as `NostrProtocol.kindForTopic`.
pub fn kind_for_topic(topic: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in topic.bytes() {
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    hash % 10_000 + 20_000
}

pub fn sign_event(identity: &Identity, kind: u32, tags: &Value, content: &str) -> Result<Value> {
    let created_at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let canonical = json!([0, identity.pubkey(), created_at, kind, tags, content]).to_string();
    let id: [u8; 32] = Sha256::digest(canonical.as_bytes()).into();
    let aux: [u8; 32] = rand::random();
    let signature = identity
        .signing
        .sign_raw(&id, &aux)
        .map_err(|e| anyhow!("cannot sign event: {e}"))?;
    Ok(json!({
        "id": hex(&id),
        "pubkey": identity.pubkey(),
        "created_at": created_at,
        "kind": kind,
        "tags": tags,
        "content": content,
        "sig": hex(&signature.to_bytes()),
    }))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
