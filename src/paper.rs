//! PaperMC Fill v3 API client: finds the latest Paper build and downloads it.
//! Old `api.papermc.io/v2` is sunset (HTTP 410), so we use `fill.papermc.io/v3`.

use std::{collections::HashMap, path::Path, time::Duration};

use anyhow::{Context, Result, anyhow};
use serde::Deserialize;
use tokio::io::AsyncWriteExt;

const API_BASE: &str = "https://fill.papermc.io/v3/projects/paper";
const USER_AGENT: &str = concat!(
    "AetherPanel/",
    env!("CARGO_PKG_VERSION"),
    " (local desktop panel)"
);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// One downloadable PaperMC server build.
#[derive(Debug, Clone)]
pub struct PaperBuild {
    pub version: String,
    pub build: u32,
    pub channel: String,
    pub file_name: String,
    pub url: String,
    pub size: u64,
}

#[derive(Deserialize)]
struct VersionsResponse {
    #[serde(default)]
    versions: Vec<VersionEntry>,
}

#[derive(Deserialize)]
struct VersionEntry {
    version: VersionInfo,
}

#[derive(Deserialize)]
struct VersionInfo {
    id: String,
}

#[derive(Deserialize)]
struct BuildEntry {
    id: u32,
    #[serde(default)]
    channel: String,
    #[serde(default)]
    downloads: HashMap<String, DownloadInfo>,
}

#[derive(Deserialize)]
struct DownloadInfo {
    name: String,
    url: String,
    #[serde(default)]
    size: u64,
}

/// Install the rustls crypto provider once per process.
///
/// rustls is built without a bundled provider, so the ring provider is
/// installed explicitly. It is pure Rust and needs no cmake.
#[allow(deprecated)]
pub fn ensure_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Build the shared HTTP client used for PaperMC requests and downloads.
///
/// Uses rustls with the ring provider (pure Rust TLS, no system OpenSSL).
pub fn http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .context("cannot build HTTP client")
}

async fn get_json<T: for<'de> Deserialize<'de>>(
    client: &reqwest::Client,
    url: &str,
) -> Result<T> {
    let response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .with_context(|| format!("request to {url} failed"))?;

    let status = response.status();
    if !status.is_success() {
        return Err(anyhow!("{url} answered with HTTP {status}"));
    }

    response
        .json::<T>()
        .await
        .with_context(|| format!("invalid JSON from {url}"))
}

/// Find the newest PaperMC version and its newest stable build.
///
/// If the newest version has no stable build yet, the newest build of any
/// channel (BETA/ALPHA) is used.
pub async fn fetch_latest_build(client: &reqwest::Client) -> Result<PaperBuild> {
    let versions: VersionsResponse = get_json(client, &format!("{API_BASE}/versions")).await?;
    let version = versions
        .versions
        .into_iter()
        .next()
        .map(|entry| entry.version.id)
        .ok_or_else(|| anyhow!("PaperMC returned an empty version list"))?;

    let builds: Vec<BuildEntry> =
        get_json(client, &format!("{API_BASE}/versions/{version}/builds")).await?;
    if builds.is_empty() {
        return Err(anyhow!("PaperMC has no builds for version {version}"));
    }

    let entry = builds
        .iter()
        .find(|build| build.channel.eq_ignore_ascii_case("STABLE"))
        .unwrap_or(&builds[0]);

    let download = entry
        .downloads
        .get("server:default")
        .ok_or_else(|| anyhow!("PaperMC build {} has no server download", entry.id))?;

    Ok(PaperBuild {
        version,
        build: entry.id,
        channel: entry.channel.clone(),
        file_name: download.name.clone(),
        url: download.url.clone(),
        size: download.size,
    })
}

/// Download a Paper build to `dest`, streaming chunks directly to disk.
///
/// `on_progress` is called with `(downloaded_bytes, total_bytes)`.
pub async fn download_build<F>(
    client: &reqwest::Client,
    build: &PaperBuild,
    dest: &Path,
    mut on_progress: F,
) -> Result<()>
where
    F: FnMut(u64, u64),
{
    let mut response = client
        .get(&build.url)
        .send()
        .await
        .context("cannot reach the PaperMC download server")?;

    let status = response.status();
    if !status.is_success() {
        return Err(anyhow!("PaperMC download answered with HTTP {status}"));
    }

    let total = response.content_length().unwrap_or(build.size);
    let tmp = dest.with_extension("jar.part");

    let mut file = tokio::fs::File::create(&tmp)
        .await
        .with_context(|| format!("cannot create {}", tmp.display()))?;

    let mut downloaded: u64 = 0;
    let result: Result<()> = async {
        while let Some(chunk) = response
            .chunk()
            .await
            .context("connection lost during PaperMC download")?
        {
            file.write_all(&chunk)
                .await
                .context("cannot write server.jar to disk")?;
            downloaded += chunk.len() as u64;
            on_progress(downloaded, total);
        }
        file.flush().await.context("cannot flush server.jar to disk")?;
        Ok(())
    }
    .await;

    drop(file);

    if let Err(err) = result {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(err);
    }

    if downloaded == 0 {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(anyhow!("PaperMC download was empty"));
    }

    tokio::fs::rename(&tmp, dest)
        .await
        .with_context(|| format!("cannot move downloaded jar to {}", dest.display()))?;

    Ok(())
}
