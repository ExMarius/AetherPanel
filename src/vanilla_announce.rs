//! Mod-free address publishing.
//!
//! The community mod is an enhancement, not a requirement: every plain
//! TCP endpoint the panel already knows — router-mapped IPv4, public
//! IPv6, our own relay's public port, the e4mc relay domain — is an
//! address a stock Minecraft client can be pointed at manually
//! (Multiplayer → Add Server), with nothing installed. This module
//! turns those endpoints into announcements: the bridge watcher feeds
//! it address snapshots per listed server, it diffs them, and changed
//! addresses are posted to a Discord webhook
//! (`AETHER_DISCORD_WEBHOOK`) so players without the mod always see the
//! current connectable address. Without the webhook nothing is posted;
//! the watcher still mirrors the consolidated address into the panel
//! console of the affected server.
//!
//! What vanilla players give up vs. the mod is structural, not a bug:
//! no in-game server discovery (announcements live outside the game),
//! no WebRTC hole-punching leg, no Cloudflare WebSocket leg and no
//! integrated voice — vanilla Minecraft only speaks plain TCP to an
//! IP/hostname the player typed in.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::json;

/// Vanilla-connectable addresses for one listed server, keyed by the
/// public listing session in the watcher's snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerAddresses {
    pub key: String,
    pub label: String,
    /// (address, kind) pairs; kind is a short human label such as
    /// "direct", "IPv6 direct", "our relay" or "e4mc relay", shown to
    /// players so they can tell a direct connection from a relayed one.
    pub addresses: Vec<(String, String)>,
}

/// One address change worth announcing (a server becoming reachable at a
/// new address set, or losing its last one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announcement {
    pub label: String,
    pub addresses: Vec<(String, String)>,
    pub online: bool,
}

/// The Discord webhook URL from `AETHER_DISCORD_WEBHOOK`, when set sanely.
pub fn webhook_from_env() -> Option<String> {
    parse_webhook(std::env::var("AETHER_DISCORD_WEBHOOK").ok().as_deref())
}

fn parse_webhook(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    if (value.starts_with("https://") || value.starts_with("http://")) && !value.is_empty() {
        Some(value.to_string())
    } else {
        None
    }
}

/// Compares two snapshots and returns the announcements for changes:
/// a server whose address set appeared or changed (online, with the new
/// set), and a server that lost all addresses or vanished (offline).
/// Servers that were already address-less stay silent.
pub fn diff(
    prev: &HashMap<String, ServerAddresses>,
    curr: &HashMap<String, ServerAddresses>,
) -> Vec<Announcement> {
    let mut out = Vec::new();
    let mut keys: Vec<&String> = curr.keys().collect();
    keys.sort();
    for key in keys {
        let current = &curr[key];
        let changed = match prev.get(key) {
            None => !current.addresses.is_empty(),
            Some(before) => before.addresses != current.addresses,
        };
        if changed && !current.addresses.is_empty() {
            out.push(Announcement {
                label: current.label.clone(),
                addresses: current.addresses.clone(),
                online: true,
            });
        }
    }
    let mut gone: Vec<&String> = prev
        .keys()
        .filter(|key| {
            !prev[*key].addresses.is_empty()
                && match curr.get(*key) {
                    None => true,
                    Some(current) => current.addresses.is_empty(),
                }
        })
        .collect();
    gone.sort();
    for key in gone {
        out.push(Announcement {
            label: prev[key].label.clone(),
            addresses: Vec::new(),
            online: false,
        });
    }
    out
}

fn sanitize(text: &str) -> String {
    text.chars()
        .map(|c| if matches!(c, '`' | '\n' | '\r') { ' ' } else { c })
        .collect()
}

/// The Discord message for one announcement. Mentions are disabled at
/// post time (`allowed_mentions: {parse: []}`), so a server name can
/// never ping the whole community.
pub fn format_message(announcement: &Announcement) -> String {
    let label = sanitize(&announcement.label);
    if announcement.online {
        let addresses = announcement
            .addresses
            .iter()
            .map(|(address, kind)| format!("`{}` ({})", sanitize(address), sanitize(kind)))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "🟢 **{label}** is online — in Minecraft: Multiplayer → Add Server, use:\n{addresses}"
        )
    } else {
        format!("🔴 **{label}** went offline.")
    }
}

/// Renders the shareable plain-text address list for one snapshot:
/// one `label: addr1, addr2` line per reachable server, sorted.
pub fn format_addresses_file(snapshot: &HashMap<String, ServerAddresses>) -> String {
    let mut rows: Vec<String> = snapshot
        .values()
        .filter(|server| !server.addresses.is_empty())
        .map(|server| {
            format!(
                "{}: {}",
                sanitize(&server.label),
                server
                    .addresses
                    .iter()
                    .map(|(address, kind)| format!("{} [{}]", sanitize(address), sanitize(kind)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
        .collect();
    rows.sort();
    let mut out = String::from(
        "# AetherPanel - vanilla join addresses (no mod needed)\n\
         # In Minecraft: Multiplayer -> Add Server, paste an address.\n",
    );
    if rows.is_empty() {
        out.push_str("# (no online server addresses yet)\n");
    } else {
        for row in rows {
            out.push_str(&row);
            out.push('\n');
        }
    }
    out
}

/// Writes the current address list so the host can copy/share it from
/// disk even without Discord or the panel UI open.
pub async fn write_addresses_file(
    path: &std::path::Path,
    snapshot: &HashMap<String, ServerAddresses>,
) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent)
                .await
                .with_context(|| format!("creating {}", parent.display()))?;
        }
    }
    tokio::fs::write(path, format_addresses_file(snapshot))
        .await
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

/// Posts one announcement message to the Discord webhook.
pub async fn post_discord(webhook: &str, content: &str) -> Result<()> {
    let body = json!({
        "content": content,
        "allowed_mentions": {"parse": []},
    });
    // reqwest here uses rustls-no-provider: building a client panics
    // unless a crypto provider was installed (main does it at startup;
    // unit tests never run main, so install idempotently here too).
    crate::paper::ensure_crypto_provider();
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .context("building the webhook HTTP client")?
        .post(webhook)
        .json(&body)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .context("posting to the Discord webhook")?
        .error_for_status()
        .context("Discord webhook rejected the announcement")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn server(
        key: &str,
        label: &str,
        addresses: &[(&str, &str)],
    ) -> (String, ServerAddresses) {
        (
            key.to_string(),
            ServerAddresses {
                key: key.to_string(),
                label: label.to_string(),
                addresses: addresses
                    .iter()
                    .map(|(address, kind)| (address.to_string(), kind.to_string()))
                    .collect(),
            },
        )
    }

    fn snapshot(entries: Vec<(String, ServerAddresses)>) -> HashMap<String, ServerAddresses> {
        entries.into_iter().collect()
    }

    #[test]
    fn webhook_parsing() {
        assert_eq!(
            parse_webhook(Some(" https://discord.com/api/webhooks/1/abc ")).as_deref(),
            Some("https://discord.com/api/webhooks/1/abc")
        );
        assert_eq!(parse_webhook(Some("discord.com/nope")), None);
        assert_eq!(parse_webhook(Some("")), None);
        assert_eq!(parse_webhook(None), None);
    }

    #[test]
    fn diff_announces_appearances_changes_and_disappearances() {
        let empty = snapshot(vec![server("s1", "Alpha", &[])]);
        let online = snapshot(vec![server("s1", "Alpha", &[("1.2.3.4:25565", "direct")])]);

        // Address-less -> address: one online announcement with the new set.
        let changes = diff(&empty, &online);
        assert_eq!(changes.len(), 1);
        assert!(changes[0].online);
        assert_eq!(
            changes[0].addresses,
            vec![("1.2.3.4:25565".to_string(), "direct".to_string())]
        );

        // Unchanged: silent.
        assert!(diff(&online, &online).is_empty());

        // Address set changed (new relay port): announce the new set.
        let moved = snapshot(vec![server(
            "s1",
            "Alpha",
            &[("1.2.3.4:25565", "direct"), ("5.6.7.8:21437", "our relay")],
        )]);
        let changes = diff(&online, &moved);
        assert_eq!(changes.len(), 1);
        assert!(changes[0].online);
        assert_eq!(changes[0].addresses.len(), 2);

        // Server vanished with addresses: one offline announcement.
        let changes = diff(&moved, &snapshot(vec![]));
        assert_eq!(changes.len(), 1);
        assert!(!changes[0].online);

        // Address-less server vanishing stays silent.
        assert!(diff(&empty, &snapshot(vec![])).is_empty());
    }

    #[test]
    fn message_format_is_safe_and_readable() {
        let announcement = Announcement {
            label: "My `Server`".to_string(),
            addresses: vec![
                ("1.2.3.4:25565".to_string(), "direct".to_string()),
                ("[2001:db8::1]:25565".to_string(), "IPv6 direct".to_string()),
            ],
            online: true,
        };
        let text = format_message(&announcement);
        assert!(text.starts_with("🟢 **My  Server **"));
        assert!(text.contains("`1.2.3.4:25565` (direct)"));
        assert!(text.contains("`[2001:db8::1]:25565` (IPv6 direct)"));

        let offline = Announcement {
            label: "Alpha".to_string(),
            addresses: Vec::new(),
            online: false,
        };
        assert_eq!(format_message(&offline), "🔴 **Alpha** went offline.");
    }

    #[test]
    fn addresses_file_is_sorted_and_skips_offline() {
        let snap = snapshot(vec![
            server("s2", "Beta", &[("5.6.7.8:25565", "direct")]),
            server("s1", "Alpha", &[]),
            server(
                "s3",
                "Gamma",
                &[("play.example.com", "direct"), ("[2001:db8::1]:25565", "IPv6 direct")],
            ),
        ]);
        let text = format_addresses_file(&snap);
        assert!(text.contains("Beta: 5.6.7.8:25565 [direct]\n"));
        assert!(text.contains("Gamma: play.example.com [direct], [2001:db8::1]:25565 [IPv6 direct]\n"));
        assert!(!text.contains("Alpha"));
        assert!(text.find("Beta") < text.find("Gamma"));

        let empty = format_addresses_file(&snapshot(vec![]));
        assert!(empty.contains("no online server addresses yet"));
    }

    #[tokio::test]
    async fn posts_announcement_to_webhook() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::oneshot::channel::<String>();
        tokio::spawn(async move {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk)).await {
                    Ok(Ok(0)) | Err(_) => break,
                    Ok(Ok(n)) => {
                        buf.extend_from_slice(&chunk[..n]);
                        let text = String::from_utf8_lossy(&buf);
                        if let Some(pos) = text.find("\r\n\r\n") {
                            let len: usize = text[..pos]
                                .lines()
                                .find_map(|line| {
                                    line.to_ascii_lowercase()
                                        .strip_prefix("content-length:")
                                        .and_then(|v| v.trim().parse().ok())
                                })
                                .unwrap_or(0);
                            if buf.len() >= pos + 4 + len || text.contains("allowed_mentions") {
                                break;
                            }
                        }
                    }
                    Ok(Err(_)) => break,
                }
            }
            let _ = stream
                .write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
                .await;
            let _ = tx.send(String::from_utf8_lossy(&buf).to_string());
        });

        post_discord(
            &format!("http://127.0.0.1:{port}/webhook"),
            "🟢 **Alpha** is online",
        )
        .await
        .unwrap();
        let captured = tokio::time::timeout(Duration::from_secs(5), rx)
            .await
            .expect("capture arrives")
            .unwrap();
        assert!(captured.contains("\"content\""), "body: {captured}");
        assert!(captured.contains("Alpha"), "body: {captured}");
        assert!(captured.contains("allowed_mentions"), "body: {captured}");
    }
}
