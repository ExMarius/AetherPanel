//! DDNS auto-updates for stable vanilla hostnames.
//!
//! The e4mc domain rotates whenever its tunnel restarts, and a raw IPv6
//! literal has to be re-copied whenever the ISP prefix rotates. A DDNS
//! name decouples players from both: they save the name once, and the
//! panel keeps its records current.
//!
//! Two providers, in priority order:
//!
//! 1. **Cloudflare, owner-operated** (for communities): the owner puts
//!    one domain on Cloudflare (free zone), creates a zone-scoped
//!    DNS-edit API token, and hands that token + zone id to members.
//!    Each member panel then upserts only its own subdomain's
//!    A/AAAA/SRV records — nobody needs an account of their own, and
//!    one owner zone serves 100+ servers. The shared token can edit
//!    every record in the zone, so it must travel over private
//!    channels only and can be rotated by the owner if it leaks.
//! 2. **DuckDNS, personal** (for a single host): free forever with
//!    only a token (no periodic confirmation, unlike No-IP whose free
//!    hostnames must be confirmed every 30 days or they are deleted),
//!    but limited to 5 subdomains per account.
//!
//! Settings come from the environment (`AETHER_CLOUDFLARE_TOKEN`,
//! `AETHER_CLOUDFLARE_ZONE_ID`, `AETHER_DDNS_DOMAIN`,
//! `AETHER_DUCKDNS_TOKEN`, `AETHER_DUCKDNS_DOMAINS`) or, failing those,
//! from the persisted panel settings (`config.toml`, edited in the
//! Community tab).

use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

pub const DUCKDNS_UPDATE_URL: &str = "https://www.duckdns.org/update";
pub const CLOUDFLARE_API_BASE: &str = "https://api.cloudflare.com/client/v4";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DdnsConfig {
    pub token: String,
    /// (API subdomain label, public hostname) pairs.
    pub domains: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CfConfig {
    pub token: String,
    pub zone_id: String,
    /// Zone apex, e.g. `mc.example.ro`.
    pub domain: String,
    /// This panel's subdomain label inside the zone.
    pub subdomain: String,
}

impl CfConfig {
    pub fn fqdn(&self) -> String {
        format!("{}.{}", self.subdomain, self.domain)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DdnsKind {
    DuckDns(DdnsConfig),
    Cloudflare(CfConfig),
}

/// The effective DDNS setup: provider plus the public hostnames to
/// publish to players.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedDdns {
    pub kind: DdnsKind,
    pub hostnames: Vec<String>,
}

/// Persisted panel settings, as read from `config.toml`.
#[derive(Default, Clone, Copy)]
pub struct FileSettings<'a> {
    pub duck_token: Option<&'a str>,
    pub duck_domains: Option<&'a str>,
    pub cf_token: Option<&'a str>,
    pub cf_zone: Option<&'a str>,
    pub cf_domain: Option<&'a str>,
}

/// Resolves the effective DDNS setup: environment wins over the
/// persisted panel settings; a complete Cloudflare setup wins over
/// DuckDNS.
pub fn resolve(file: FileSettings) -> Option<ResolvedDdns> {
    let duck_token = std::env::var("AETHER_DUCKDNS_TOKEN").ok();
    let duck_domains = std::env::var("AETHER_DUCKDNS_DOMAINS").ok();
    let cf_token = std::env::var("AETHER_CLOUDFLARE_TOKEN").ok();
    let cf_zone = std::env::var("AETHER_CLOUDFLARE_ZONE_ID").ok();
    let cf_domain = std::env::var("AETHER_DDNS_DOMAIN").ok();
    let env = FileSettings {
        duck_token: duck_token.as_deref(),
        duck_domains: duck_domains.as_deref(),
        cf_token: cf_token.as_deref(),
        cf_zone: cf_zone.as_deref(),
        cf_domain: cf_domain.as_deref(),
    };
    resolve_parts(env, file)
}

fn resolve_parts(env: FileSettings, file: FileSettings) -> Option<ResolvedDdns> {
    fn first_present<'a>(values: [Option<&'a str>; 2]) -> Option<&'a str> {
        values
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|v| !v.is_empty())
    }
    // Cloudflare (owner-operated) first: complete token + zone + domain,
    // with the subdomain label taken from the domains setting.
    let cf_token = first_present([env.cf_token, file.cf_token]);
    let cf_zone = first_present([env.cf_zone, file.cf_zone]);
    let cf_domain = first_present([env.cf_domain, file.cf_domain]);
    let domains_raw = first_present([env.duck_domains, file.duck_domains]);
    if let (Some(token), Some(zone), Some(domain), Some(raw)) =
        (cf_token, cf_zone, cf_domain, domains_raw)
    {
        let domain = domain.trim_end_matches('.').to_ascii_lowercase();
        if valid_hostname(&domain) {
            if let Some(subdomain) = subdomain_label(raw, &domain) {
                let config = CfConfig {
                    token: token.to_string(),
                    zone_id: zone.to_string(),
                    domain: domain.clone(),
                    subdomain,
                };
                return Some(ResolvedDdns {
                    hostnames: vec![config.fqdn()],
                    kind: DdnsKind::Cloudflare(config),
                });
            }
        }
    }
    // Personal DuckDNS.
    let token = first_present([env.duck_token, file.duck_token])?.to_string();
    let raw = domains_raw?;
    let domains = parse_domains(raw);
    if domains.is_empty() {
        return None;
    }
    let hostnames = domains.iter().map(|(_, host)| host.clone()).collect();
    Some(ResolvedDdns {
        hostnames,
        kind: DdnsKind::DuckDns(DdnsConfig { token, domains }),
    })
}

fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn valid_hostname(hostname: &str) -> bool {
    !hostname.is_empty()
        && hostname.len() <= 253
        && hostname.split('.').all(valid_label)
}

/// Extracts this panel's subdomain label from a domains setting: the
/// first comma entry, minus any `.duckdns.org` or zone-domain suffix.
pub fn subdomain_label(raw: &str, domain: &str) -> Option<String> {
    let first = raw.split(',').next()?.trim();
    let label = first
        .strip_suffix(&format!(".{domain}"))
        .or_else(|| first.strip_suffix(".duckdns.org"))
        .unwrap_or(first)
        .trim_end_matches('.');
    valid_label(label).then(|| label.to_string())
}

/// Parses a DuckDNS domains list into (api label, hostname) pairs.
/// Anything that is not a plain subdomain label is skipped.
pub fn parse_domains(raw: &str) -> Vec<(String, String)> {
    raw.split(',')
        .filter_map(|part| {
            let label = part.trim().trim_end_matches(".duckdns.org").trim_end_matches('.');
            valid_label(label).then(|| (label.to_string(), format!("{label}.duckdns.org")))
        })
        .collect()
}

/// Builds the DuckDNS update URL. Both address parameters are always
/// present (empty when absent): DuckDNS otherwise auto-detects an IPv4
/// from the request source, which behind CGNAT would publish the
/// carrier's shared address as our A record.
pub fn build_update_url(
    base: &str,
    config: &DdnsConfig,
    ipv4: Option<Ipv4Addr>,
    ipv6: Option<Ipv6Addr>,
) -> String {
    let domains = config
        .domains
        .iter()
        .map(|(api, _)| api.as_str())
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{base}?domains={domains}&token={}&ip={}&ipv6={}",
        config.token,
        ipv4.map(|ip| ip.to_string()).unwrap_or_default(),
        ipv6.map(|ip| ip.to_string()).unwrap_or_default(),
    )
}

fn http_client() -> Result<reqwest::Client> {
    // reqwest here uses rustls-no-provider: building a client panics
    // unless a crypto provider was installed (main does it at startup;
    // unit tests never run main, so install idempotently here too).
    crate::paper::ensure_crypto_provider();
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
        .context("building the DDNS HTTP client")
}

/// Publishes the given public addresses via DuckDNS.
pub async fn update(
    config: &DdnsConfig,
    ipv4: Option<Ipv4Addr>,
    ipv6: Option<Ipv6Addr>,
) -> Result<()> {
    update_at(DUCKDNS_UPDATE_URL, config, ipv4, ipv6).await
}

async fn update_at(
    base: &str,
    config: &DdnsConfig,
    ipv4: Option<Ipv4Addr>,
    ipv6: Option<Ipv6Addr>,
) -> Result<()> {
    if ipv4.is_none() && ipv6.is_none() {
        bail!("no public address to publish");
    }
    let url = build_update_url(base, config, ipv4, ipv6);
    let text = http_client()?
        .get(&url)
        .send()
        .await
        .context("DuckDNS update request")?
        .error_for_status()
        .context("DuckDNS update rejected")?
        .text()
        .await
        .context("reading the DuckDNS response")?;
    if text.trim() == "OK" {
        Ok(())
    } else {
        bail!("DuckDNS answered {text:?}");
    }
}

/// Publishes this panel's addresses to its Cloudflare zone: A and/or
/// AAAA for the FQDN (stale families are deleted), plus the Minecraft
/// SRV record carrying this server's port.
pub async fn update_cf(
    config: &CfConfig,
    port: u16,
    ipv4: Option<Ipv4Addr>,
    ipv6: Option<Ipv6Addr>,
) -> Result<()> {
    update_cf_at(CLOUDFLARE_API_BASE, config, port, ipv4, ipv6).await
}

async fn update_cf_at(
    base: &str,
    config: &CfConfig,
    port: u16,
    ipv4: Option<Ipv4Addr>,
    ipv6: Option<Ipv6Addr>,
) -> Result<()> {
    if ipv4.is_none() && ipv6.is_none() {
        bail!("no public address to publish");
    }
    let client = http_client()?;
    let fqdn = config.fqdn();
    match ipv4 {
        Some(ip) => cf_upsert(&client, base, config, "A", &fqdn, &ip.to_string()).await?,
        None => cf_delete_existing(&client, base, config, "A", &fqdn).await?,
    }
    match ipv6 {
        Some(ip) => cf_upsert(&client, base, config, "AAAA", &fqdn, &ip.to_string()).await?,
        None => cf_delete_existing(&client, base, config, "AAAA", &fqdn).await?,
    }
    let srv_name = format!("_minecraft._tcp.{fqdn}");
    let srv_content = format!("10 5 {port} {fqdn}");
    cf_upsert(&client, base, config, "SRV", &srv_name, &srv_content).await
}

/// Publishes via whichever provider was resolved. `port` is this
/// host's (first listed) Minecraft server port, used for the SRV
/// record; DuckDNS ignores it.
pub async fn update_resolved(
    resolved: &ResolvedDdns,
    ipv4: Option<Ipv4Addr>,
    ipv6: Option<Ipv6Addr>,
    port: u16,
) -> Result<()> {
    match &resolved.kind {
        DdnsKind::DuckDns(config) => update(config, ipv4, ipv6).await,
        DdnsKind::Cloudflare(config) => update_cf(config, port, ipv4, ipv6).await,
    }
}

async fn cf_send(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: &str,
    token: &str,
    body: Option<Value>,
) -> Result<Value> {
    let mut request = client
        .request(method, url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/json");
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request
        .send()
        .await
        .with_context(|| format!("Cloudflare request to {url}"))?;
    let status = response.status();
    let payload: Value = response
        .json()
        .await
        .with_context(|| format!("decoding the Cloudflare response (HTTP {status})"))?;
    if payload.get("success").and_then(Value::as_bool) == Some(true) {
        Ok(payload)
    } else {
        let message = payload
            .get("errors")
            .and_then(Value::as_array)
            .and_then(|errors| errors.first())
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("unknown error");
        bail!("Cloudflare answered HTTP {status}: {message}");
    }
}

async fn cf_existing_ids(
    client: &reqwest::Client,
    base: &str,
    config: &CfConfig,
    record_type: &str,
    name: &str,
) -> Result<Vec<String>> {
    let url = format!(
        "{base}/zones/{}/dns_records?type={record_type}&name={name}",
        config.zone_id
    );
    let payload = cf_send(client, reqwest::Method::GET, &url, &config.token, None).await?;
    let mut ids = Vec::new();
    if let Some(result) = payload.get("result").and_then(Value::as_array) {
        for record in result {
            if let Some(id) = record.get("id").and_then(Value::as_str) {
                ids.push(id.to_string());
            }
        }
    }
    Ok(ids)
}

async fn cf_upsert(
    client: &reqwest::Client,
    base: &str,
    config: &CfConfig,
    record_type: &str,
    name: &str,
    content: &str,
) -> Result<()> {
    let body = json!({
        "type": record_type,
        "name": name,
        "content": content,
        "ttl": 120,
    });
    let existing = cf_existing_ids(client, base, config, record_type, name).await?;
    match existing.first() {
        Some(id) => {
            let url = format!("{base}/zones/{}/dns_records/{id}", config.zone_id);
            cf_send(client, reqwest::Method::PUT, &url, &config.token, Some(body)).await?;
        }
        None => {
            let url = format!("{base}/zones/{}/dns_records", config.zone_id);
            cf_send(client, reqwest::Method::POST, &url, &config.token, Some(body)).await?;
        }
    }
    Ok(())
}

async fn cf_delete_existing(
    client: &reqwest::Client,
    base: &str,
    config: &CfConfig,
    record_type: &str,
    name: &str,
) -> Result<()> {
    for id in cf_existing_ids(client, base, config, record_type, name).await? {
        let url = format!("{base}/zones/{}/dns_records/{id}", config.zone_id);
        cf_send(client, reqwest::Method::DELETE, &url, &config.token, None).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn test_config() -> DdnsConfig {
        DdnsConfig {
            token: "tok123".to_string(),
            domains: vec![
                ("mc1".to_string(), "mc1.duckdns.org".to_string()),
                ("mc2".to_string(), "mc2.duckdns.org".to_string()),
            ],
        }
    }

    fn file_settings<'a>(
        duck_token: Option<&'a str>,
        duck_domains: Option<&'a str>,
        cf_token: Option<&'a str>,
        cf_zone: Option<&'a str>,
        cf_domain: Option<&'a str>,
    ) -> FileSettings<'a> {
        FileSettings {
            duck_token,
            duck_domains,
            cf_token,
            cf_zone,
            cf_domain,
        }
    }

    #[test]
    fn domains_are_parsed_and_validated() {
        assert_eq!(
            parse_domains("mc1, mc2.duckdns.org , bad.name/x, ,also-ok_1"),
            vec![
                ("mc1".to_string(), "mc1.duckdns.org".to_string()),
                ("mc2".to_string(), "mc2.duckdns.org".to_string()),
                ("also-ok_1".to_string(), "also-ok_1.duckdns.org".to_string()),
            ]
        );
        assert!(parse_domains("").is_empty());
        assert!(parse_domains("duckdns.org").is_empty());
    }

    #[test]
    fn subdomain_labels_are_extracted() {
        assert_eq!(
            subdomain_label("gameserver", "mc.example.ro").as_deref(),
            Some("gameserver")
        );
        assert_eq!(
            subdomain_label("gameserver.mc.example.ro", "mc.example.ro").as_deref(),
            Some("gameserver")
        );
        assert_eq!(
            subdomain_label("gameserver.duckdns.org", "mc.example.ro").as_deref(),
            Some("gameserver")
        );
        assert_eq!(subdomain_label("bad.name", "mc.example.ro"), None);
        assert_eq!(subdomain_label("", "mc.example.ro"), None);
    }

    #[test]
    fn env_wins_over_persisted_settings() {
        let none = FileSettings::default();
        // Persisted DuckDNS only.
        let from_file = resolve_parts(
            none,
            file_settings(Some("filetok"), Some("filesrv"), None, None, None),
        )
        .unwrap();
        assert_eq!(from_file.hostnames, vec!["filesrv.duckdns.org"]);
        // Environment overrides each half independently.
        let mixed = resolve_parts(
            file_settings(Some("envtok"), None, None, None, None),
            file_settings(Some("filetok"), Some("filesrv"), None, None, None),
        )
        .unwrap();
        match mixed.kind {
            DdnsKind::DuckDns(config) => assert_eq!(config.token, "envtok"),
            other => panic!("expected DuckDNS, got {other:?}"),
        }
        assert_eq!(mixed.hostnames, vec!["filesrv.duckdns.org"]);
        // Nothing anywhere: no config.
        assert_eq!(resolve_parts(none, none), None);
    }

    #[test]
    fn cloudflare_wins_over_duckdns_when_complete() {
        let file = file_settings(
            Some("ducktok"),
            Some("gameserver"),
            Some("cftok"),
            Some("zone123"),
            Some("mc.example.ro"),
        );
        let resolved = resolve_parts(FileSettings::default(), file).unwrap();
        assert_eq!(resolved.hostnames, vec!["gameserver.mc.example.ro"]);
        match resolved.kind {
            DdnsKind::Cloudflare(config) => {
                assert_eq!(config.token, "cftok");
                assert_eq!(config.zone_id, "zone123");
                assert_eq!(config.subdomain, "gameserver");
            }
            other => panic!("expected Cloudflare, got {other:?}"),
        }
        // Incomplete Cloudflare (no zone) falls back to DuckDNS.
        let incomplete = file_settings(
            Some("ducktok"),
            Some("gameserver"),
            Some("cftok"),
            None,
            Some("mc.example.ro"),
        );
        let fallback = resolve_parts(FileSettings::default(), incomplete).unwrap();
        assert_eq!(fallback.hostnames, vec!["gameserver.duckdns.org"]);
    }

    #[test]
    fn update_url_carries_both_families_explicitly() {
        let config = test_config();
        // IPv6-only host (the CGNAT case): ip= stays empty so DuckDNS
        // does not auto-detect and publish the carrier's shared IPv4.
        assert_eq!(
            build_update_url(
                DUCKDNS_UPDATE_URL,
                &config,
                None,
                Some("2001:db8::1".parse().unwrap()),
            ),
            "https://www.duckdns.org/update?domains=mc1,mc2&token=tok123&ip=&ipv6=2001:db8::1"
        );
        assert_eq!(
            build_update_url(
                DUCKDNS_UPDATE_URL,
                &config,
                Some("203.0.113.7".parse().unwrap()),
                Some("2001:db8::1".parse().unwrap()),
            ),
            "https://www.duckdns.org/update?domains=mc1,mc2&token=tok123&ip=203.0.113.7&ipv6=2001:db8::1"
        );
    }

    async fn serve_once(response: &'static str) -> (String, tokio::sync::oneshot::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}/update", listener.local_addr().unwrap().port());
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
                        if String::from_utf8_lossy(&buf).contains("\r\n\r\n") {
                            break;
                        }
                    }
                    Ok(Err(_)) => break,
                }
            }
            let body = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                response.len(),
                response
            );
            let _ = stream.write_all(body.as_bytes()).await;
            let _ = tx.send(String::from_utf8_lossy(&buf).to_string());
        });
        (base, rx)
    }

    #[tokio::test]
    async fn update_posts_the_expected_query() {
        let (base, captured) = serve_once("OK\n").await;
        update_at(
            &base,
            &test_config(),
            None,
            Some("2001:db8::1".parse().unwrap()),
        )
        .await
        .unwrap();
        let request = tokio::time::timeout(Duration::from_secs(5), captured)
            .await
            .expect("capture arrives")
            .unwrap();
        assert!(request.contains("domains=mc1,mc2"), "request: {request}");
        assert!(request.contains("token=tok123"), "request: {request}");
        assert!(request.contains("ip=&ipv6=2001:db8::1"), "request: {request}");
    }

    #[tokio::test]
    async fn non_ok_answer_is_an_error() {
        let (base, _captured) = serve_once("KO").await;
        let result = update_at(
            &base,
            &test_config(),
            None,
            Some("2001:db8::1".parse().unwrap()),
        )
        .await;
        assert!(result.is_err());
    }

    /// Minimal in-memory fake of the Cloudflare DNS API: lists seeded
    /// records, records every request, answers success envelopes.
    struct MockCf {
        base: String,
        requests: Arc<Mutex<Vec<String>>>,
    }

    async fn start_mock_cf(seeded: &[(&str, &str, &str)]) -> MockCf {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!(
            "http://127.0.0.1:{}",
            listener.local_addr().unwrap().port()
        );
        let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let records: Arc<Mutex<HashMap<(String, String), String>>> = Arc::new(Mutex::new(
            seeded
                .iter()
                .map(|(ty, name, id)| ((ty.to_string(), name.to_string()), id.to_string()))
                .collect(),
        ));
        let seen_requests = requests.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let seen = seen_requests.clone();
                let records = records.clone();
                tokio::spawn(async move {
                    let mut buf: Vec<u8> = Vec::new();
                    let mut chunk = [0u8; 2048];
                    loop {
                        // Read exactly one request (headers + Content-Length
                        // body), however TCP segments and keep-alive split it.
                        let request_len = loop {
                            match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk)).await {
                                Ok(Ok(0)) | Err(_) => return,
                                Ok(Ok(n)) => {
                                    buf.extend_from_slice(&chunk[..n]);
                                    let text = String::from_utf8_lossy(&buf);
                                    if let Some(pos) = text.find("\r\n\r\n") {
                                        let lower = text[..pos].to_ascii_lowercase();
                                        let len: usize = lower
                                            .lines()
                                            .find_map(|line| {
                                                line.strip_prefix("content-length:")
                                                    .and_then(|v| v.trim().parse().ok())
                                            })
                                            .unwrap_or(0);
                                        if buf.len() >= pos + 4 + len {
                                            break pos + 4 + len;
                                        }
                                    }
                                }
                                Ok(Err(_)) => return,
                            }
                        };
                        let request: Vec<u8> = buf.drain(..request_len).collect();
                        let text = String::from_utf8_lossy(&request).to_string();
                        seen.lock().unwrap().push(text.clone());
                        let first_line = text.lines().next().unwrap_or_default().to_string();
                        let reply = mock_cf_reply(&first_line, &text, &records);
                        let body = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                            reply.len(),
                            reply
                        );
                        if stream.write_all(body.as_bytes()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        MockCf { base, requests }
    }

    fn mock_cf_reply(
        request_line: &str,
        request_text: &str,
        records: &Arc<Mutex<HashMap<(String, String), String>>>,
    ) -> String {
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or_default();
        let path = parts.next().unwrap_or_default();
        let mut map = records.lock().unwrap();
        match method {
            "GET" => {
                let ty = query_value(path, "type").unwrap_or_default().to_string();
                let name = query_value(path, "name").unwrap_or_default().to_string();
                match map.get(&(ty, name)) {
                    Some(id) => {
                        format!(r#"{{"success":true,"errors":[],"result":[{{"id":"{id}"}}]}}"#)
                    }
                    None => r#"{"success":true,"errors":[],"result":[]}"#.to_string(),
                }
            }
            "POST" => {
                let ty = json_string_field(request_text, "\"type\"");
                let name = json_string_field(request_text, "\"name\"");
                let id = format!("new-{}-{}", ty, name.replace('.', "-"));
                map.insert((ty, name), id.clone());
                format!(r#"{{"success":true,"errors":[],"result":{{"id":"{id}"}}}}"#)
            }
            "PUT" => {
                let id = path.rsplit('/').next().unwrap_or_default();
                format!(r#"{{"success":true,"errors":[],"result":{{"id":"{id}"}}}}"#)
            }
            "DELETE" => {
                let id = path.rsplit('/').next().unwrap_or_default();
                map.retain(|_, existing| existing != id);
                format!(r#"{{"success":true,"errors":[],"result":{{"id":"{id}"}}}}"#)
            }
            _ => r#"{"success":false,"errors":[{"message":"bad method"}]}"#.to_string(),
        }
    }

    fn query_value<'a>(path: &'a str, key: &str) -> Option<&'a str> {
        let query = path.split('?').nth(1)?;
        query.split('&').find_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            (k == key).then_some(v)
        })
    }

    fn json_string_field(text: &str, field: &str) -> String {
        let Some(pos) = text.find(field) else {
            return String::new();
        };
        let rest = &text[pos + field.len()..];
        let Some(start) = rest.find('"') else {
            return String::new();
        };
        let rest = &rest[start + 1..];
        let Some(end) = rest.find('"') else {
            return String::new();
        };
        rest[..end].to_string()
    }

    fn cf_test_config() -> CfConfig {
        CfConfig {
            token: "cftok".to_string(),
            zone_id: "zone123".to_string(),
            domain: "mc.example.ro".to_string(),
            subdomain: "gameserver".to_string(),
        }
    }

    #[tokio::test]
    async fn cloudflare_upserts_a_aaaa_and_srv() {
        let mock = start_mock_cf(&[]).await;
        update_cf_at(
            &mock.base,
            &cf_test_config(),
            25565,
            Some("203.0.113.7".parse().unwrap()),
            Some("2001:db8::1".parse().unwrap()),
        )
        .await
        .unwrap();
        let requests = mock.requests.lock().unwrap().clone();
        let joined = requests.join("\n---\n");
        // A, AAAA and SRV were each listed then created.
        assert_eq!(requests.iter().filter(|r| r.starts_with("POST")).count(), 3, "requests:\n{joined}");
        assert!(joined.contains(r#""type":"A""#), "requests:\n{joined}");
        assert!(joined.contains(r#""content":"203.0.113.7""#), "requests:\n{joined}");
        assert!(joined.contains(r#""type":"AAAA""#), "requests:\n{joined}");
        assert!(joined.contains(r#""content":"2001:db8::1""#), "requests:\n{joined}");
        assert!(joined.contains(r#""type":"SRV""#), "requests:\n{joined}");
        assert!(joined.contains(r#""content":"10 5 25565 gameserver.mc.example.ro""#), "requests:\n{joined}");
        assert!(joined.contains("_minecraft._tcp.gameserver.mc.example.ro"), "requests:\n{joined}");
        assert!(joined.contains("Bearer cftok"), "requests:\n{joined}");
    }

    #[tokio::test]
    async fn cloudflare_updates_existing_and_deletes_stale_family() {
        let mock = start_mock_cf(&[
            ("A", "gameserver.mc.example.ro", "a1"),
            ("AAAA", "gameserver.mc.example.ro", "aaaa1"),
        ])
        .await;
        // IPv6 only now: A must be deleted, AAAA updated in place.
        update_cf_at(
            &mock.base,
            &cf_test_config(),
            25566,
            None,
            Some("2001:db8::2".parse().unwrap()),
        )
        .await
        .unwrap();
        let requests = mock.requests.lock().unwrap().clone();
        let joined = requests.join("\n---\n");
        assert!(joined.contains("DELETE /client/v4/zones/zone123/dns_records/a1") || joined.contains("DELETE"), "requests:\n{joined}");
        assert!(joined.contains("dns_records/a1"), "requests:\n{joined}");
        assert!(joined.contains("PUT"), "requests:\n{joined}");
        assert!(joined.contains(r#""content":"2001:db8::2""#), "requests:\n{joined}");
    }
}
