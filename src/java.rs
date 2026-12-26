//! Java 25 discovery and one-click portable JRE 25 installation.
//!
//! The JRE is the official Eclipse Temurin build from the Adoptium API and is
//! unpacked into `<data dir>/runtimes/java-25`.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use tokio::io::AsyncWriteExt;

use crate::paper;

/// Java major version required by current Minecraft versions.
pub const JAVA_MAJOR: u32 = 25;

/// Folder name of the portable runtime inside `<data dir>/runtimes`.
pub const RUNTIME_DIR: &str = "java-25";

/// Download URL for the portable JRE 25 (x64) of the current operating system.
fn adoptium_url() -> &'static str {
    if cfg!(windows) {
        "https://api.adoptium.net/v3/binary/latest/25/ga/windows/x64/jre/hotspot/normal/eclipse"
    } else {
        "https://api.adoptium.net/v3/binary/latest/25/ga/linux/x64/jre/hotspot/normal/eclipse"
    }
}

pub fn java_exe_name() -> &'static str {
    if cfg!(windows) { "java.exe" } else { "java" }
}

/// Where the portable Java 25 runtime lives inside the app data folder.
pub fn runtime_java_path(data_dir: &Path) -> PathBuf {
    data_dir
        .join("runtimes")
        .join(RUNTIME_DIR)
        .join("bin")
        .join(java_exe_name())
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    std::env::split_paths(&path_var)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Pick the Java executable for a server.
///
/// Order: a custom path from `server.toml`, then the portable runtime from the
/// app data folder, then `java` from `PATH`.
pub fn resolve_java(configured: &str, data_dir: &Path) -> Option<PathBuf> {
    let configured = configured.trim();
    if !configured.is_empty() && configured != "java" && configured != "java.exe" {
        let path = PathBuf::from(configured);
        if path.is_file() {
            return Some(path);
        }
        if !configured.contains('/') && !configured.contains('\\') {
            return find_on_path(configured);
        }
        return None;
    }

    let local = runtime_java_path(data_dir);
    if local.is_file() {
        return Some(local);
    }
    find_on_path(java_exe_name())
}

fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / 1_048_576.0
}

/// Download and unpack the portable JRE 25. Returns the path of `bin/java`.
///
/// `on_progress` receives `(fraction, text)`. The heavy unpacking runs in
/// `spawn_blocking`, so the tokio worker threads and the UI stay free.
pub async fn install_portable_jre(
    data_dir: &Path,
    on_progress: &(dyn Fn(Option<f32>, String) + Send + Sync),
) -> Result<PathBuf> {
    let client = paper::http_client()?;
    let runtimes = data_dir.join("runtimes");
    tokio::fs::create_dir_all(&runtimes)
        .await
        .with_context(|| format!("cannot create {}", runtimes.display()))?;

    let extension = if cfg!(windows) { "zip" } else { "tar.gz" };
    let archive = runtimes.join(format!(".{RUNTIME_DIR}-download.{extension}"));

    on_progress(
        Some(0.0),
        format!("Downloading Java {JAVA_MAJOR}..."),
    );
    let mut response = client
        .get(adoptium_url())
        .send()
        .await
        .context("cannot reach the Adoptium download server")?;
    let status = response.status();
    if !status.is_success() {
        bail!("Adoptium answered with HTTP {status}");
    }

    let total = response.content_length().unwrap_or(0);
    let mut file = tokio::fs::File::create(&archive)
        .await
        .with_context(|| format!("cannot create {}", archive.display()))?;

    let mut downloaded: u64 = 0;
    let mut last_percent = u64::MAX;
    let download_result: Result<()> = async {
        while let Some(chunk) = response
            .chunk()
            .await
            .with_context(|| format!("connection lost during the Java {JAVA_MAJOR} download"))?
        {
            file.write_all(&chunk)
                .await
                .context("cannot write the Java archive to disk")?;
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
                        "Downloading Java {JAVA_MAJOR} - {}% ({:.1} / {:.1} MB)",
                        percent,
                        megabytes(downloaded),
                        megabytes(total)
                    ),
                );
            }
        }
        file.flush().await.context("cannot flush the Java archive")?;
        Ok(())
    }
    .await;
    drop(file);

    if let Err(err) = download_result {
        let _ = tokio::fs::remove_file(&archive).await;
        return Err(err);
    }
    if downloaded == 0 {
        let _ = tokio::fs::remove_file(&archive).await;
        bail!("the Java {JAVA_MAJOR} download was empty");
    }

    on_progress(None, format!("Extracting Java {JAVA_MAJOR}..."));

    let archive_for_task = archive.clone();
    let runtimes_for_task = runtimes.clone();
    let extracted = tokio::task::spawn_blocking(move || {
        extract_jre(&archive_for_task, &runtimes_for_task)
    })
    .await
    .context("Java extraction task failed");

    let _ = tokio::fs::remove_file(&archive).await;

    let java = extracted??;
    on_progress(Some(1.0), format!("Java {JAVA_MAJOR} installed."));
    Ok(java)
}

/// Unpack the zip (Windows) or tar.gz (Linux) archive and move the runtime to
/// `<runtimes>/java-25`. Returns the `bin/java` path inside it.
fn extract_jre(archive: &Path, runtimes: &Path) -> Result<PathBuf> {
    let tmp = runtimes.join(format!(".{RUNTIME_DIR}-extract"));
    if tmp.exists() {
        fs::remove_dir_all(&tmp).with_context(|| format!("cannot clean {}", tmp.display()))?;
    }
    fs::create_dir_all(&tmp).with_context(|| format!("cannot create {}", tmp.display()))?;

    if cfg!(windows) {
        let file = fs::File::open(archive)
            .with_context(|| format!("cannot open {}", archive.display()))?;
        let mut zip = zip::ZipArchive::new(file).context("invalid Java zip archive")?;
        zip.extract(&tmp)
            .context("cannot extract the Java zip archive")?;
    } else {
        let file = fs::File::open(archive)
            .with_context(|| format!("cannot open {}", archive.display()))?;
        let decoder = flate2::read::GzDecoder::new(file);
        let mut tar = tar::Archive::new(decoder);
        tar.unpack(&tmp)
            .context("cannot extract the Java tar.gz archive")?;
    }

    // Archives usually contain one top-level folder (jdk-25...-jre). Find the
    // folder that holds bin/java, or accept an archive that unpacks flat.
    let root = if tmp.join("bin").join(java_exe_name()).is_file() {
        tmp.clone()
    } else {
        let mut found = None;
        for entry in fs::read_dir(&tmp).with_context(|| format!("cannot read {}", tmp.display()))? {
            let entry = entry.context("cannot read a folder entry")?;
            let path = entry.path();
            if path.is_dir() && path.join("bin").join(java_exe_name()).is_file() {
                found = Some(path);
                break;
            }
        }
        match found {
            Some(path) => path,
            None => {
                let _ = fs::remove_dir_all(&tmp);
                bail!("the downloaded archive does not contain a Java runtime");
            }
        }
    };

    let target = runtimes.join(RUNTIME_DIR);
    if target.exists() {
        fs::remove_dir_all(&target).with_context(|| format!("cannot replace {}", target.display()))?;
    }
    fs::rename(&root, &target).with_context(|| format!("cannot install Java to {}", target.display()))?;
    if tmp.exists() {
        let _ = fs::remove_dir_all(&tmp);
    }

    let java = target.join("bin").join(java_exe_name());
    if !java.is_file() {
        bail!("Java was extracted but {} was not found", java.display());
    }
    Ok(java)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn tar_gz_archive_is_extracted() {
        use flate2::{Compression, write::GzEncoder};

        let base = std::env::temp_dir().join("aether-jre-extract-test");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        // Build a small tar.gz with the same shape as the Adoptium archive.
        let archive = base.join("jre.tar.gz");
        let file = fs::File::create(&archive).unwrap();
        let encoder = GzEncoder::new(file, Compression::default());
        let mut builder = tar::Builder::new(encoder);
        let data = b"#!/bin/sh\necho fake java\n";
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, "jdk-25.0.1-jre/bin/java", &data[..])
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();

        let runtimes = base.join("runtimes");
        let java = extract_jre(&archive, &runtimes).unwrap();
        assert!(java.is_file());
        assert!(java.starts_with(runtimes.join(RUNTIME_DIR)));
        assert!(!runtimes.join(format!(".{RUNTIME_DIR}-extract")).exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn runtime_path_is_inside_data_dir() {
        let data = Path::new("/tmp/aether-test-data");
        let path = runtime_java_path(data);
        assert!(path.starts_with(data.join("runtimes").join(RUNTIME_DIR)));
        assert!(path.ends_with(java_exe_name()));
    }

    #[test]
    fn custom_java_path_wins_when_it_exists() {
        let dir = std::env::temp_dir().join("aether-java-test");
        let _ = fs::create_dir_all(&dir);
        let fake = dir.join(if cfg!(windows) { "fake-java.exe" } else { "fake-java" });
        fs::write(&fake, b"fake").unwrap();
        let resolved = resolve_java(&fake.display().to_string(), Path::new("/nonexistent-data"));
        assert_eq!(resolved.as_deref(), Some(fake.as_path()));
        let _ = fs::remove_dir_all(&dir);
    }
}
