//! File manager operations for a server folder: safe path resolution,
//! listing, reading, writing and deleting. All calls are async (`tokio::fs`).

use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};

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
        let modified = metadata
            .as_ref()
            .and_then(|meta| meta.modified().ok())
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|age| age.as_secs());
        entries.push(FileEntry {
            rel: child_rel(rel, &name),
            name,
            is_dir,
            size,
            modified,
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

/// Checks a file or folder name typed by the user or taken from a dropped file.
pub fn check_name(name: &str) -> Result<()> {
    let name = name.trim();
    if name.is_empty() {
        bail!("the name cannot be empty");
    }
    if name == "." || name == ".." {
        bail!("invalid name: {name}");
    }
    if name.chars().count() > 200 {
        bail!("the name is too long");
    }
    if name
        .chars()
        .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        bail!("the name contains characters that are not allowed: {name}");
    }
    Ok(())
}

/// Create an empty folder inside `parent_rel`. Existing names are never replaced.
pub async fn create_folder(root: &Path, parent_rel: &str, name: &str) -> Result<()> {
    check_name(name)?;
    let parent = resolve_in_dir(root, parent_rel)?;
    let path = parent.join(name.trim());
    if tokio::fs::try_exists(&path).await.unwrap_or(false) {
        bail!("{} already exists here", name.trim());
    }
    tokio::fs::create_dir(&path)
        .await
        .with_context(|| format!("cannot create folder {}", name.trim()))?;
    Ok(())
}

/// Rename a file or folder in place. Existing names are never replaced.
pub async fn rename_path(root: &Path, rel: &str, new_name: &str) -> Result<()> {
    check_name(new_name)?;
    if rel.trim().is_empty() {
        bail!("refusing to rename the server folder itself");
    }
    let from = resolve_in_dir(root, rel)?;
    let to = from.with_file_name(new_name.trim());
    if tokio::fs::try_exists(&to).await.unwrap_or(false) {
        bail!("{} already exists here", new_name.trim());
    }
    tokio::fs::rename(&from, &to)
        .await
        .with_context(|| format!("cannot rename {rel}"))?;
    Ok(())
}

/// Copy dropped files into `folder_rel`. Folders are refused and existing names are never replaced.
pub async fn copy_into_folder(root: &Path, folder_rel: &str, sources: &[PathBuf]) -> Result<usize> {
    let target_dir = resolve_in_dir(root, folder_rel)?;
    let mut copied = 0;
    for source in sources {
        let name = source
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| anyhow!("invalid file name: {}", source.display()))?
            .to_string();
        check_name(&name)?;
        let metadata = tokio::fs::metadata(source)
            .await
            .with_context(|| format!("cannot read {name}"))?;
        if metadata.is_dir() {
            bail!("folders cannot be copied yet: {name}");
        }
        let target = target_dir.join(&name);
        if tokio::fs::try_exists(&target).await.unwrap_or(false) {
            bail!("{name} already exists in this folder");
        }
        tokio::fs::copy(source, &target)
            .await
            .with_context(|| format!("cannot copy {name}"))?;
        copied += 1;
    }
    Ok(copied)
}

#[cfg(test)]
mod name_checks {
    use super::*;

    #[test]
    fn names_are_checked() {
        assert!(check_name("plugins").is_ok());
        assert!(check_name("world backup 2").is_ok());
        assert!(check_name("").is_err());
        assert!(check_name("..").is_err());
        assert!(check_name("a/b").is_err());
        assert!(check_name("a\\b").is_err());
        assert!(check_name("bad:name").is_err());
    }
}

/// Move entries into the folder `dest_rel`. Names that already exist there are never replaced,
/// and a folder cannot be moved into itself.
pub async fn move_paths(root: &Path, rels: &[String], dest_rel: &str) -> Result<usize> {
    let dest_dir = resolve_in_dir(root, dest_rel)?;
    if !tokio::fs::metadata(&dest_dir).await.map(|m| m.is_dir()).unwrap_or(false) {
        bail!("destination folder not found: {dest_rel}");
    }
    let dest_clean = dest_rel.trim().trim_matches('/').to_string();
    let mut moved = 0;
    for rel in rels {
        let rel = rel.trim().trim_matches('/').to_string();
        if rel.is_empty() {
            bail!("refusing to move the server folder itself");
        }
        if dest_clean == rel || dest_clean.starts_with(&format!("{rel}/")) {
            bail!("cannot move '{rel}' into itself");
        }
        let from = resolve_in_dir(root, &rel)?;
        let name = from
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .context("invalid name")?;
        let to = dest_dir.join(&name);
        if tokio::fs::try_exists(&to).await.unwrap_or(false) {
            bail!("{name} already exists in the destination");
        }
        tokio::fs::rename(&from, &to)
            .await
            .with_context(|| format!("cannot move {rel}"))?;
        moved += 1;
    }
    Ok(moved)
}

/// Zip the given entries (folders recursively) into `parent_rel/zip_name`. The archive
/// never replaces an existing file. Links are skipped, like in backups.
pub async fn archive_paths(
    root: &Path,
    rels: &[String],
    parent_rel: &str,
    zip_name: &str,
) -> Result<String> {
    check_name(zip_name)?;
    let mut name = zip_name.trim().to_string();
    if !name.to_ascii_lowercase().ends_with(".zip") {
        name.push_str(".zip");
    }
    let parent = resolve_in_dir(root, parent_rel)?;
    let target = parent.join(&name);
    if tokio::fs::try_exists(&target).await.unwrap_or(false) {
        bail!("{name} already exists here");
    }
    let mut sources = Vec::new();
    for rel in rels {
        if rel.trim().trim_matches('/').is_empty() {
            bail!("refusing to archive the server folder itself");
        }
        sources.push(resolve_in_dir(root, rel)?);
    }
    let root = root.to_path_buf();
    let result_name = name.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let file = std::fs::File::create(&target).context("cannot create the archive")?;
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for source in &sources {
            add_to_zip(&mut zip, &root, source, options)?;
        }
        zip.finish().context("cannot finish the archive")?;
        Ok(())
    })
    .await
    .context("archive task stopped")??;
    Ok(result_name)
}

fn add_to_zip<W: std::io::Write + std::io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    root: &Path,
    path: &Path,
    options: zip::write::SimpleFileOptions,
) -> Result<()> {
    let metadata = std::fs::symlink_metadata(path)
        .with_context(|| format!("cannot read {}", path.display()))?;
    // Links are skipped so the archive cannot pull in files from outside the folder.
    if metadata.file_type().is_symlink() {
        return Ok(());
    }
    let rel = path
        .strip_prefix(root)
        .context("path outside the server folder")?
        .to_string_lossy()
        .replace('\\', "/");
    if metadata.is_dir() {
        zip.add_directory(format!("{rel}/"), options)?;
        for entry in std::fs::read_dir(path).with_context(|| format!("cannot read {rel}"))? {
            add_to_zip(zip, root, &entry?.path(), options)?;
        }
    } else if metadata.is_file() {
        zip.start_file(rel.clone(), options)?;
        let mut input = std::fs::File::open(path).with_context(|| format!("cannot open {rel}"))?;
        std::io::copy(&mut input, zip)?;
    }
    Ok(())
}
