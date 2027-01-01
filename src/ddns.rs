//! DuckDNS auto-updates for a stable vanilla hostname.
//!
//! The e4mc domain rotates whenever its tunnel restarts, and a raw IPv6
//! literal has to be re-copied whenever the ISP prefix rotates. A DDNS
//! name (`<name>.duckdns.org`) decouples players from both: they save
//! the name once, and the panel keeps its AAAA (public IPv6) and A
//! (router-mapped public IPv4, when there is one) records current.
//!
//! DuckDNS over No-IP for the free tier: DuckDNS is free forever with
//! only a token (no periodic confirmation); No-IP free hostnames must
//! be confirmed every 30 days or they are deleted, and IP updates do
//! not count as confirmation.
//!
//! Opt-in via `AETHER_DUCKDNS_TOKEN` + `AETHER_DUCKDNS_DOMAINS`
//! (comma-separated subdomain labels). Without them nothing changes.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use anyhow::{bail, Context, Result};

pub const DUCKDNS_UPDATE_URL: &str = "https://www.duckdns.org/update";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DdnsConfig {
    pub token: String,
    /// (API subdomain label, public hostname) pairs.
    pub domains: Vec<(String, String)>,
}

/// The DuckDNS config from the environment, when both variables are set.
pub fn config_from_env() -> Option<DdnsConfig> {
    config_from_parts(
        std::env::var("AETHER_DUCKDNS_TOKEN").ok().as_deref(),
        std::env::var("AETHER_DUCKDNS_DOMAINS").ok().as_deref(),
        None,
        None,
    )
}

/// The effective DuckDNS config: environment variables win, then the
/// persisted panel settings (`config.toml`, edited in the Community tab).
pub fn effective_config(
    file_token: Option<&str>,
    file_domains: Option<&str>,
) -> Option<DdnsConfig> {
    config_from_parts(
        std::env::var("AETHER_DUCKDNS_TOKEN").ok().as_deref(),
        std::env::var("AETHER_DUCKDNS_DOMAINS").ok().as_deref(),
        file_token,
        file_domains,
    )
}

fn config_from_parts(
    env_token: Option<&str>,
    env_domains: Option<&str>,
    file_token: Option<&str>,
    file_domains: Option<&str>,
) -> Option<DdnsConfig> {
    fn first_present<'a>(values: [Option<&'a str>; 2]) -> Option<&'a str> {
        values
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|v| !v.is_empty())
    }
    let token = first_present([env_token, file_token])?.to_string();
    let raw = first_present([env_domains, file_domains])?;
    let domains = parse_domains(raw);
    if domains.is_empty() {
        return None;
    }
    Some(DdnsConfig { token, domains })
}

/// Parses the `AETHER_DUCKDNS_DOMAINS` list into (api label, hostname)
/// pairs. A trailing `.duckdns.org` suffix is accepted and stripped for
/// the API label; anything that is not a plain subdomain label is
/// skipped.
pub fn parse_domains(raw: &str) -> Vec<(String, String)> {
    raw.split(',')
        .filter_map(|part| {
            let label = part.trim().trim_end_matches(".duckdns.org").trim_end_matches('.');
            if label.is_empty()
                || label.contains('.')
                || !label
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                return None;
            }
            Some((label.to_string(), format!("{label}.duckdns.org")))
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

/// Publishes the given public addresses to DuckDNS.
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
    // reqwest here uses rustls-no-provider: building a client panics
    // unless a crypto provider was installed (main does it at startup;
    // unit tests never run main, so install idempotently here too).
    crate::paper::ensure_crypto_provider();
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
        .context("building the DDNS HTTP client")?;
    let url = build_update_url(base, config, ipv4, ipv6);
    let text = client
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

#[cfg(test)]
mod tests {
    use super::*;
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
    fn env_wins_over_persisted_settings() {
        // Persisted only.
        let from_file = config_from_parts(None, None, Some("filetok"), Some("filesrv")).unwrap();
        assert_eq!(from_file.token, "filetok");
        assert_eq!(from_file.domains[0].1, "filesrv.duckdns.org");
        // Environment overrides each half independently.
        let mixed = config_from_parts(Some("envtok"), None, Some("filetok"), Some("filesrv"))
            .unwrap();
        assert_eq!(mixed.token, "envtok");
        assert_eq!(mixed.domains[0].1, "filesrv.duckdns.org");
        // Empty env values fall back to the persisted ones.
        let fallback =
            config_from_parts(Some("  "), Some(""), Some("filetok"), Some("filesrv")).unwrap();
        assert_eq!(fallback.token, "filetok");
        // Nothing anywhere: no config.
        assert_eq!(config_from_parts(None, None, None, None), None);
        assert_eq!(config_from_parts(Some("tok"), None, None, None), None);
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
}
