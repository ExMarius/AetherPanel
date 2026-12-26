//! File manager operations for a server folder: safe path resolution,
//! listing, reading, writing and deleting. All calls are async (`tokio::fs`).

use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::models::FileEntry;

/// Largest file the built-in editor opens.
pub const MAX_EDIT_BYTES: u64 = 512 * 1024;

/// Join a relative path from the UI to the server folder. Absolute paths and
/// `..` components are rejected so nothing outside the folder is touched.
pub fn resolve_in_dir(root: &Path, rel: &str) -> Result<PathBuf> {
    let rel = rel.trim().replace('\\', "/");
    let mut path = root.to_path_buf();
    for component in Path::new(&rel).components() {
        match component {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            _ => bail!("invalid path: {rel}"),
        }
    }
    Ok(path)
}

/// Human readable size: B, KB, MB or GB.
pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let value = bytes as f64;
    if value >= GB {
        format!("{:.2} GB", value / GB)
    } else if value >= MB {
        format!("{:.1} MB", value / MB)
    } else if value >= KB {
        format!("{:.1} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}

/// True for files the editor can show as text.
pub fn is_text_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const KNOWN_NAMES: &[&str] = &[
        "server.properties",
        "bukkit.yml",
        "spigot.yml",
        "paper-global.yml",
        "paper-world-defaults.yml",
        "eula.txt",
        "ops.json",
        "whitelist.json",
        "banned-players.json",
        "banned-ips.json",
        "permissions.yml",
        "commands.yml",
        "help.yml",
        "config.yml",
    ];
    if KNOWN_NAMES.contains(&lower.as_str()) {
        return true;
    }
    let extension = Path::new(&lower)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("");
    matches!(
        extension,
        "txt"
            | "log"
            | "json"
            | "toml"
            | "yml"
            | "yaml"
            | "properties"
            | "conf"
            | "cfg"
            | "ini"
            | "md"
            | "sh"
            | "bat"
            | "csv"
    )
}

fn child_rel(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{}/{name}", parent.trim_end_matches('/'))
    }
}

/// List one folder inside the server folder. Folders come first, then files,
/// both sorted by name.
pub async fn list_dir(root: &Path, rel: &str) -> Result<Vec<FileEntry>> {
    let dir = resolve_in_dir(root, rel)?;
    let mut read_dir = tokio::fs::read_dir(&dir)
        .await
        .with_context(|| format!("cannot open folder {}", dir.display()))?;

    let mut entries = Vec::new();
    while let Some(entry) = read_dir
        .next_entry()
        .await
        .with_context(|| format!("cannot read folder {}", dir.display()))?
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        let metadata = entry.metadata().await.ok();
        let is_dir = metadata.as_ref().map(|meta| meta.is_dir()).unwrap_or(false);
        let size = if is_dir {
            0
        } else {
            metadata.as_ref().map(|meta| meta.len()).unwrap_or(0)
        };
        entries.push(FileEntry {
            rel: child_rel(rel, &name),
            name,
            is_dir,
            size,
        });
    }

    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    Ok(entries)
}

/// Read a text file for the editor.
pub async fn read_text_file(root: &Path, rel: &str) -> Result<String> {
    let path = resolve_in_dir(root, rel)?;
    let metadata = tokio::fs::metadata(&path)
        .await
        .with_context(|| format!("cannot read {rel}"))?;
    if metadata.len() > MAX_EDIT_BYTES {
        bail!("{rel} is too large to edit (max 512 KB).");
    }
    let bytes = tokio::fs::read(&path)
        .await
        .with_context(|| format!("cannot read {rel}"))?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
}

/// Save editor content directly to disk.
pub async fn write_text_file(root: &Path, rel: &str, content: &str) -> Result<()> {
    let path = resolve_in_dir(root, rel)?;
    tokio::fs::write(&path, content.as_bytes())
        .await
        .with_context(|| format!("cannot write {rel}"))?;
    Ok(())
}

/// Delete a file, or a folder with everything inside it.
pub async fn delete_path(root: &Path, rel: &str) -> Result<()> {
    if rel.trim().is_empty() {
        bail!("refusing to delete the server folder itself");
    }
    let path = resolve_in_dir(root, rel)?;
    let metadata = tokio::fs::metadata(&path)
        .await
        .with_context(|| format!("cannot find {rel}"))?;
    if metadata.is_dir() {
        tokio::fs::remove_dir_all(&path)
            .await
            .with_context(|| format!("cannot delete folder {rel}"))?;
    } else {
        tokio::fs::remove_file(&path)
            .await
            .with_context(|| format!("cannot delete file {rel}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_rejects_escaping_paths() {
        let root = Path::new("/srv/mc");
        assert_eq!(
            resolve_in_dir(root, "world/level.dat").unwrap(),
            PathBuf::from("/srv/mc/world/level.dat")
        );
        assert_eq!(resolve_in_dir(root, "").unwrap(), PathBuf::from("/srv/mc"));
        assert!(resolve_in_dir(root, "../server.toml").is_err());
        assert!(resolve_in_dir(root, "world/../../etc/passwd").is_err());
        assert!(resolve_in_dir(root, "/etc/passwd").is_err());
    }

    #[test]
    fn sizes_are_formatted() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(2048), "2.0 KB");
        assert_eq!(format_size(3 * 1024 * 1024), "3.0 MB");
    }

    #[test]
    fn text_files_are_recognized() {
        assert!(is_text_file("server.properties"));
        assert!(is_text_file("bukkit.yml"));
        assert!(is_text_file("paper-global.yml"));
        assert!(is_text_file("ops.json"));
        assert!(is_text_file("logs/latest.log"));
        assert!(is_text_file("server.toml"));
        assert!(!is_text_file("server.jar"));
        assert!(!is_text_file("world/region/r.0.0.mca"));
    }
}
