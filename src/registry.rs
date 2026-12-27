//! HTTP client for the optional community registry prototype.
//!
//! The registry is deliberately separate from the desktop panel. Set
//! `AETHER_REGISTRY_URL` to enable automatic publication; without it the
//! community UI shows a configuration message and publication is disabled.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryEntry {
    pub id: String,
    pub name: String,
    pub address: String,
    pub port: u16,
}

#[derive(Clone)]
pub struct RegistryClient {
    base_url: String,
    http: reqwest::Client,
}

pub fn is_configured() -> bool {
    std::env::var("AETHER_REGISTRY_URL")
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false)
}

impl RegistryClient {
    pub fn from_env() -> Option<Self> {
        let base_url = std::env::var("AETHER_REGISTRY_URL").ok()?;
        let base_url = base_url.trim().trim_end_matches('/').to_string();
        if base_url.is_empty() {
            return None;
        }
        let http = reqwest::Client::builder()
            .user_agent(concat!("AetherPanel/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .build()
            .ok()?;
        Some(Self { base_url, http })
    }

    pub async fn register(&self, entry: &RegistryEntry) -> Result<()> {
        let url = format!("{}/servers/{}", self.base_url, entry.id);
        let response = self
            .http
            .put(url)
            .json(entry)
            .send()
            .await
            .context("cannot reach the community registry")?;
        let status = response.status();
        if !status.is_success() {
            bail!("community registry answered with HTTP {status}");
        }
        Ok(())
    }

    pub async fn unregister(&self, id: &str) -> Result<()> {
        let url = format!("{}/servers/{id}", self.base_url);
        let response = self
            .http
            .delete(url)
            .send()
            .await
            .context("cannot reach the community registry")?;
        let status = response.status();
        if !status.is_success() && status != reqwest::StatusCode::NOT_FOUND {
            bail!("community registry answered with HTTP {status}");
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub async fn list(&self) -> Result<Vec<RegistryEntry>> {
        let url = format!("{}/servers", self.base_url);
        let response = self
            .http
            .get(url)
            .send()
            .await
            .context("cannot reach the community registry")?;
        let status = response.status();
        if !status.is_success() {
            bail!("community registry answered with HTTP {status}");
        }
        response
            .json::<Vec<RegistryEntry>>()
            .await
            .context("invalid community registry response")
    }
}

/// Stable, URL-safe identifier derived from the panel's server path.
/// FNV-1a keeps the value bounded even for long server paths and remains the
/// same for registration and removal after a restart.
pub fn registry_id(server_id: &str) -> String {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in server_id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

pub fn entry(server_id: &str, name: String, address: String, port: u16) -> RegistryEntry {
    RegistryEntry {
        id: registry_id(server_id),
        name,
        address,
        port,
    }
}

#[cfg(test)]
mod tests {
    use super::{entry, registry_id};

    #[test]
    fn registry_id_is_stable_and_url_safe() {
        assert_eq!(registry_id("abc"), registry_id("abc"));
        assert_ne!(registry_id("a/b"), registry_id("a/c"));
        assert_eq!(registry_id("a/b").len(), 16);
        assert!(registry_id("a/b").chars().all(|ch| ch.is_ascii_hexdigit()));
    }

    #[test]
    fn entry_uses_the_stable_identifier() {
        let entry = entry("server", "Survival".to_string(), "tcABCDEFGHIJKLMNOP".to_string(), 25565);
        assert_eq!(entry.id, registry_id("server"));
        assert_eq!(entry.port, 25565);
    }
}
