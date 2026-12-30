//! Zip backups of a server folder, kept in the panel data folder.
//!
//! Layout: `<data>/backups/<server id>/backup_<unix seconds>.zip`. At most
//! `MAX_BACKUPS` archives are kept; creating one more removes the oldest.
//! Restore needs the server to be stopped. It extracts into a sibling folder
//! first and only then swaps it in, so a failed extraction leaves the server
//! folder untouched.

use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

pub const MAX_BACKUPS: usize = 5;
const PREFIX: &str = "backup_";
const SUFFIX: &str = ".zip";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupInfo {
    pub name: String,
    pub size: u64,
    /// Unix seconds taken from the file name.
    pub created: u64,
}

/// Folder that holds the backups of one server.
///
/// Plain slugs keep their folder name. Other ids (servers loaded from a folder
/// use the full folder path as id) are mapped to a stable hashed folder name,
/// so the result is always one safe folder directly under `<data>/backups`.
pub fn backups_dir(data_dir: &Path, server_id: &str) -> Result<PathBuf> {
    if server_id.is_empty() {
        bail!("invalid server id for backups: empty");
    }
    let is_slug = server_id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let folder = if is_slug {
        server_id.to_string()
    } else {
        let hash = Sha256::digest(server_id.as_bytes());
        let hex: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
        format!("server-{hex}")
    };
    Ok(data_dir.join("backups").join(folder))
}

/// Checks that a name is one of our archive names, so no path can escape the folder.
pub fn check_backup_name(name: &str) -> Result<u64> {
    let stamp = name
        .strip_prefix(PREFIX)
        .and_then(|rest| rest.strip_suffix(SUFFIX))
        .filter(|stamp| !stamp.is_empty() && stamp.chars().all(|c| c.is_ascii_digit()))
        .context("not a backup name")?;
    stamp.parse::<u64>().context("invalid backup time")
}

/// Existing backups, newest first. A missing folder means no backups.
pub fn list(dir: &Path) -> Result<Vec<BackupInfo>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(created) = check_backup_name(&name) else {
            continue;
        };
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        out.push(BackupInfo { name, size, created });
    }
    out.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.name.cmp(&a.name)));
    Ok(out)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Zips everything under `server_dir` into a new archive and returns its file name.
pub fn create(server_dir: &Path, dir: &Path) -> Result<String> {
    if !server_dir.is_dir() {
        bail!("server folder does not exist: {}", server_dir.display());
    }
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;

    // Keep room for the new archive: remove the oldest ones beyond the limit.
    let existing = list(dir)?;
    for old in existing.iter().skip(MAX_BACKUPS.saturating_sub(1)) {
        fs::remove_file(dir.join(&old.name))
            .with_context(|| format!("cannot remove old backup {}", old.name))?;
    }

    let mut stamp = now_secs();
    // Two backups in the same second must not overwrite each other.
    while dir.join(format!("{PREFIX}{stamp}{SUFFIX}")).exists() {
        stamp += 1;
    }
    let name = format!("{PREFIX}{stamp}{SUFFIX}");
    let target = dir.join(&name);
    let partial = dir.join(format!("{name}.partial"));

    let result = write_zip(server_dir, &partial);
    if let Err(err) = result {
        let _ = fs::remove_file(&partial);
        return Err(err);
    }
    fs::rename(&partial, &target).with_context(|| format!("cannot finish {name}"))?;
    Ok(name)
}

fn write_zip(server_dir: &Path, partial: &Path) -> Result<()> {
    let file = fs::File::create(partial).with_context(|| format!("cannot write {}", partial.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    add_dir(&mut zip, server_dir, server_dir, options)?;
    zip.finish().context("cannot finish the archive")?;
    Ok(())
}

fn add_dir<W: Write + std::io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    root: &Path,
    dir: &Path,
    options: zip::write::SimpleFileOptions,
) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        // Links are skipped so the archive cannot pull in files from outside the folder.
        if file_type.is_symlink() {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .context("path outside the server folder")?
            .to_string_lossy()
            .replace('\\', "/");
        if file_type.is_dir() {
            zip.add_directory(format!("{rel}/"), options)?;
            add_dir(zip, root, &path, options)?;
        } else if file_type.is_file() {
            zip.start_file(rel, options)?;
            let mut input = fs::File::open(&path).with_context(|| format!("cannot read {}", path.display()))?;
            std::io::copy(&mut input, zip)?;
        }
    }
    Ok(())
}

pub fn delete(dir: &Path, name: &str) -> Result<()> {
    check_backup_name(name)?;
    fs::remove_file(dir.join(name)).with_context(|| format!("cannot delete {name}"))
}

/// Replaces the server folder with the content of the archive. The caller must stop the server first.
pub fn restore(server_dir: &Path, dir: &Path, name: &str) -> Result<()> {
    check_backup_name(name)?;
    let archive = dir.join(name);
    let file = fs::File::open(&archive).with_context(|| format!("cannot open {name}"))?;
    let mut zip = zip::ZipArchive::new(file).context("the backup is not a valid archive")?;

    let parent = server_dir.parent().context("server folder has no parent")?;
    let base = server_dir
        .file_name()
        .and_then(|n| n.to_str())
        .context("invalid server folder name")?
        .to_string();
    let staging = parent.join(format!(".{base}.restore"));
    let old = parent.join(format!(".{base}.old"));
    let _ = fs::remove_dir_all(&staging);
    let _ = fs::remove_dir_all(&old);

    // Extract first. If this fails the server folder has not been touched yet.
    if let Err(err) = zip.extract(&staging) {
        let _ = fs::remove_dir_all(&staging);
        return Err(err).context("cannot extract the backup");
    }

    // Swap: old folder aside, restored folder in, then remove the old one.
    if server_dir.exists() {
        fs::rename(server_dir, &old).context("cannot move the current server folder aside")?;
    }
    if let Err(err) = fs::rename(&staging, server_dir) {
        if old.exists() {
            let _ = fs::rename(&old, server_dir);
        }
        return Err(err).context("cannot put the restored folder in place");
    }
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

/// Reads a file from a backup, used by the console-free tests.
pub fn read_entry(dir: &Path, name: &str, entry: &str) -> Result<Vec<u8>> {
    check_backup_name(name)?;
    let file = fs::File::open(dir.join(name))?;
    let mut zip = zip::ZipArchive::new(file)?;
    let mut buf = Vec::new();
    zip.by_name(entry)?.read_to_end(&mut buf)?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aether-backup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn names_are_checked() {
        assert!(check_backup_name("backup_1700000000.zip").is_ok());
        assert!(check_backup_name("../backup_1.zip").is_err());
        assert!(check_backup_name("backup_.zip").is_err());
        assert!(check_backup_name("other.zip").is_err());
    }

    #[test]
    fn ids_map_to_safe_folders() {
        let data = Path::new("/data");
        let root = data.join("backups");
        assert_eq!(
            backups_dir(data, "my-server_1").unwrap(),
            root.join("my-server_1")
        );
        let path_id = backups_dir(data, "/tmp/servers/survival-smp").unwrap();
        let traversal = backups_dir(data, "../etc").unwrap();
        assert_eq!(path_id.parent(), Some(root.as_path()));
        assert_eq!(traversal.parent(), Some(root.as_path()));
        assert!(path_id.file_name().unwrap().to_string_lossy().starts_with("server-"));
        assert!(backups_dir(data, "").is_err());
    }

    #[test]
    fn create_list_restore_roundtrip() {
        let root = temp("roundtrip");
        let server = root.join("server");
        fs::create_dir_all(server.join("world")).unwrap();
        fs::write(server.join("server.properties"), "port=25565\n").unwrap();
        fs::write(server.join("world/level.dat"), "abc").unwrap();

        let store = root.join("store");
        let name = create(&server, &store).unwrap();
        let listed = list(&store).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, name);
        assert_eq!(read_entry(&store, &name, "world/level.dat").unwrap(), b"abc");

        fs::write(server.join("server.properties"), "changed").unwrap();
        restore(&server, &store, &name).unwrap();
        assert_eq!(fs::read_to_string(server.join("server.properties")).unwrap(), "port=25565\n");
        assert!(!root.join(".server.old").exists());

        delete(&store, &name).unwrap();
        assert!(list(&store).unwrap().is_empty());
        fs::remove_dir_all(&root).ok();
    }
}
