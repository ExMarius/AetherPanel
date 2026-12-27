//! Automatic LAN discovery for the community prototype.
//!
//! Panels broadcast small JSON announcements on the local network. The Fabric
//! client collects them and expires entries when a panel stops announcing.
//! This is deliberately a prototype transport: LAN clients can observe the
//! Tailcat capabilities, so it must not be exposed to untrusted networks.

use std::{
    collections::HashMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use tokio::{net::UdpSocket, sync::mpsc, time::MissedTickBehavior};

use crate::registry::RegistryEntry;

pub const DISCOVERY_PORT: u16 = 47_823;
const BROADCAST_INTERVAL: Duration = Duration::from_secs(5);
const DESTINATIONS: [&str; 2] = ["255.255.255.255", "127.0.0.1"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryMessage {
    pub panel: String,
    pub action: String,
    pub entry: RegistryEntry,
}

/// Sends community entries to clients on the same LAN.
#[derive(Clone)]
pub struct Discovery {
    panel_id: String,
    tx: mpsc::UnboundedSender<DiscoveryMessage>,
}

impl Discovery {
    pub fn spawn() -> Self {
        let panel_id = format!(
            "{:x}-{:x}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(run(panel_id.clone(), rx));
        Self { panel_id, tx }
    }

    pub fn put(&self, entry: RegistryEntry) {
        self.send("put", entry);
    }

    pub fn remove(&self, entry: &RegistryEntry) {
        self.send("delete", entry.clone());
    }

    fn send(&self, action: &str, entry: RegistryEntry) {
        let _ = self.tx.send(DiscoveryMessage {
            panel: self.panel_id.clone(),
            action: action.to_string(),
            entry,
        });
    }
}

async fn run(panel_id: String, mut rx: mpsc::UnboundedReceiver<DiscoveryMessage>) {
    let socket = match UdpSocket::bind(("0.0.0.0", 0)).await {
        Ok(socket) => socket,
        Err(err) => {
            tracing::warn!("cannot start community LAN discovery: {err}");
            return;
        }
    };
    if let Err(err) = socket.set_broadcast(true) {
        tracing::warn!("cannot enable community LAN broadcast: {err}");
        return;
    }

    let mut tick = tokio::time::interval(BROADCAST_INTERVAL);
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut entries: HashMap<String, DiscoveryMessage> = HashMap::new();

    loop {
        tokio::select! {
            message = rx.recv() => {
                let Some(message) = message else {
                    break;
                };
                let key = message.entry.id.clone();
                if message.action == "delete" {
                    entries.remove(&key);
                } else {
                    entries.insert(key, message.clone());
                }
                broadcast(&socket, &panel_id, &message).await;
            }
            _ = tick.tick() => {
                for message in entries.values() {
                    broadcast(&socket, &panel_id, message).await;
                }
            }
        }
    }
}

async fn broadcast(socket: &UdpSocket, panel_id: &str, message: &DiscoveryMessage) {
    // The panel id is already in the message; this assertion keeps a malformed
    // internal message from being sent with a different identity.
    if message.panel != panel_id {
        return;
    }
    let Ok(body) = serde_json::to_vec(message) else {
        return;
    };
    for destination in DESTINATIONS {
        if let Err(err) = socket
            .send_to(&body, (destination, DISCOVERY_PORT))
            .await
        {
            tracing::debug!("community LAN broadcast to {destination} failed: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DiscoveryMessage, DISCOVERY_PORT};
    use crate::registry::entry;

    #[test]
    fn discovery_message_uses_the_registry_entry_shape() {
        let message = DiscoveryMessage {
            panel: "panel-1".to_string(),
            action: "put".to_string(),
            entry: entry(
                "server",
                "Survival".to_string(),
                "tcABCDEFGHIJKLMNOP".to_string(),
                25566,
            ),
        };
        let json = serde_json::to_value(&message).unwrap();
        assert_eq!(json["panel"], "panel-1");
        assert_eq!(json["action"], "put");
        assert_eq!(json["entry"]["port"], 25566);
        assert_eq!(DISCOVERY_PORT, 47_823);
    }
}
