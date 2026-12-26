//! Auto-updater: checks the latest GitHub release, downloads the executable
//! for this OS and replaces the running binary with `self-replace`.

use std::path::Path;

use anyhow::{Context, Result, bail};
use tokio::io::AsyncWriteExt;

use crate::{models::UpdateInfo, paper};

const RELEASES_API: &str = "https://api.github.com/repos/ExMarius/AetherPanel/releases/latest";

/// File name of the release asset built for this operating system.
pub fn asset_name() -> &'static str {
    if cfg!(windows) {
        "aetherpanel-windows-x86_64.exe"
    } else {
        "aetherpanel-linux-x86_64"
    }
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Parse `v0.3.0` / `0.3.0` / `0.3.0-beta.1` into numeric parts.
fn parse_version(text: &str) -> Option<Vec<u64>> {
    let trimmed = text.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let parts: Option<Vec<u64>> = core.split('.').map(|part| part.parse::<u64>().ok()).collect();
    let parts = parts?;
    if parts.is_empty() { None } else { Some(parts) }
}

/// True when `remote` is a newer semantic version than `current`.
pub fn is_newer(remote: &str, current: &str) -> bool {
    let (Some(remote), Some(current)) = (parse_version(remote), parse_version(current)) else {
        return false;
    };
    let length = remote.len().max(current.len());
    for index in 0..length {
        let a = remote.get(index).copied().unwrap_or(0);
        let b = current.get(index).copied().unwrap_or(0);
        if a != b {
            return a > b;
        }
    }
    false
}

/// Call the GitHub API and return the update when a newer version exists.
/// Releases with non-version tags (for example `latest`) are ignored.
pub async fn check_latest(client: &reqwest::Client) -> Result<Option<UpdateInfo>> {
    let response = client
        .get(RELEASES_API)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .context("cannot reach GitHub")?;
    let status = response.status();
    if !status.is_success() {
        bail!("GitHub answered with HTTP {status}");
    }

    let body: serde_json::Value = response
        .json()
        .await
        .context("invalid GitHub release response")?;

    let tag = body.get("tag_name").and_then(|value| value.as_str()).unwrap_or("");
    let Some(version) = parse_version(tag).map(|_| {
        tag.trim()
            .trim_start_matches(['v', 'V'])
            .split(['-', '+'])
            .next()
            .unwrap_or("")
            .to_string()
    }) else {
        return Ok(None);
    };

    if !is_newer(&version, current_version()) {
        return Ok(None);
    }

    let wanted = asset_name();
    let Some(url) = body
        .get("assets")
        .and_then(|assets| assets.as_array())
        .and_then(|assets| {
            assets.iter().find_map(|asset| {
                let name = asset.get("name").and_then(|value| value.as_str())?;
                if name != wanted {
                    return None;
                }
                asset
                    .get("browser_download_url")
                    .and_then(|value| value.as_str())
                    .map(|url| url.to_string())
            })
        })
    else {
        return Ok(None);
    };

    Ok(Some(UpdateInfo { version, url }))
}

fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / 1_048_576.0
}

/// Download the new executable and replace the running binary. The caller
/// restarts the app afterwards by spawning `current_exe()` again.
pub async fn download_and_apply(
    url: &str,
    version: &str,
    data_dir: &Path,
    on_progress: &(dyn Fn(Option<f32>, String) + Send + Sync),
) -> Result<()> {
    let client = paper::http_client()?;
    let update_dir = data_dir.join("update");
    tokio::fs::create_dir_all(&update_dir)
        .await
        .with_context(|| format!("cannot create {}", update_dir.display()))?;

    let extension = if cfg!(windows) { ".exe" } else { "" };
    let new_exe = update_dir.join(format!("aetherpanel-{version}{extension}"));

    on_progress(Some(0.0), "Downloading the new version...".to_string());
    let mut response = client
        .get(url)
        .send()
        .await
        .context("cannot reach the release download server")?;
    let status = response.status();
    if !status.is_success() {
        bail!("the download server answered with HTTP {status}");
    }

    let total = response.content_length().unwrap_or(0);
    let mut file = tokio::fs::File::create(&new_exe)
        .await
        .with_context(|| format!("cannot create {}", new_exe.display()))?;

    let mut downloaded: u64 = 0;
    let mut last_percent = u64::MAX;
    let download_result: Result<()> = async {
        while let Some(chunk) = response
            .chunk()
            .await
            .context("connection lost during the update download")?
        {
            file.write_all(&chunk)
                .await
                .context("cannot write the update file")?;
            downloaded += chunk.len() as u64;
            let percent = if total > 0 {
                (downloaded.saturating_mul(100) / total).min(100)
            } else {
                0
            };
            if percent != last_percent {
                last_percent = percent;
                let fraction = if total > 0 {
                    Some(percent as f32 / 100.0)
                } else {
                    None
                };
                on_progress(
                    fraction,
                    format!(
                        "Downloading the new version - {}% ({:.1} / {:.1} MB)",
                        percent,
                        megabytes(downloaded),
                        megabytes(total)
                    ),
                );
            }
        }
        file.flush().await.context("cannot flush the update file")?;
        Ok(())
    }
    .await;
    drop(file);

    if let Err(err) = download_result {
        let _ = tokio::fs::remove_file(&new_exe).await;
        return Err(err);
    }
    if downloaded == 0 {
        let _ = tokio::fs::remove_file(&new_exe).await;
        bail!("the update download was empty");
    }

    on_progress(None, "Installing the update...".to_string());
    let path = new_exe.clone();
    tokio::task::spawn_blocking(move || self_replace::self_replace(&path))
        .await
        .context("update task failed")?
        .context("cannot replace the AetherPanel executable")?;

    on_progress(Some(1.0), "Update installed. Restarting...".to_string());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("v0.10.0", "0.9.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("latest", "0.1.0"));
        assert!(!is_newer("", "0.1.0"));
        assert!(is_newer("0.3.0-beta.1", "0.2.0"));
    }
}
