//! Minecraft player lists (operators, whitelist, banned players) read from the server folder.
//!
//! Changes are not written to these files by the panel. The panel sends commands
//! (`op`, `whitelist add`, `ban`, ...) to the running server, which resolves the
//! UUIDs and saves the files itself.

use std::{path::Path, time::Instant};

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Ops,
    Whitelist,
    Banned,
}

impl ListKind {
    pub const ALL: [ListKind; 3] = [ListKind::Ops, ListKind::Whitelist, ListKind::Banned];

    pub fn file_name(self) -> &'static str {
        match self {
            ListKind::Ops => "ops.json",
            ListKind::Whitelist => "whitelist.json",
            ListKind::Banned => "banned-players.json",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            ListKind::Ops => "Operators",
            ListKind::Whitelist => "Whitelist",
            ListKind::Banned => "Banned players",
        }
    }

    pub fn add_label(self) -> &'static str {
        match self {
            ListKind::Ops => "Op",
            ListKind::Whitelist => "Add to whitelist",
            ListKind::Banned => "Ban",
        }
    }

    pub fn remove_label(self) -> &'static str {
        match self {
            ListKind::Ops => "Deop",
            ListKind::Whitelist => "Remove",
            ListKind::Banned => "Unban",
        }
    }

    pub fn add_command(self) -> &'static str {
        match self {
            ListKind::Ops => "op",
            ListKind::Whitelist => "whitelist add",
            ListKind::Banned => "ban",
        }
    }

    pub fn remove_command(self) -> &'static str {
        match self {
            ListKind::Ops => "deop",
            ListKind::Whitelist => "whitelist remove",
            ListKind::Banned => "pardon",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerEntry {
    pub name: String,
    pub uuid: String,
}

#[derive(Deserialize)]
struct RawEntry {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    uuid: Option<String>,
}

/// Cached contents of the three lists for one server.
#[derive(Debug, Default)]
pub struct PlayerLists {
    pub ops: Vec<PlayerEntry>,
    pub whitelist: Vec<PlayerEntry>,
    pub banned: Vec<PlayerEntry>,
    pub error: Option<String>,
    pub loaded_at: Option<Instant>,
}

impl PlayerLists {
    /// Reads all three files. A missing file is an empty list; a broken file is reported in `error`.
    pub fn load(dir: &Path) -> Self {
        let mut lists = Self {
            loaded_at: Some(Instant::now()),
            ..Default::default()
        };
        let mut errors = Vec::new();
        for kind in ListKind::ALL {
            match read_list(dir, kind) {
                Ok(entries) => match kind {
                    ListKind::Ops => lists.ops = entries,
                    ListKind::Whitelist => lists.whitelist = entries,
                    ListKind::Banned => lists.banned = entries,
                },
                Err(err) => errors.push(format!("{}: {err}", kind.file_name())),
            }
        }
        if !errors.is_empty() {
            lists.error = Some(errors.join("; "));
        }
        lists
    }

    pub fn get(&self, kind: ListKind) -> &[PlayerEntry] {
        match kind {
            ListKind::Ops => &self.ops,
            ListKind::Whitelist => &self.whitelist,
            ListKind::Banned => &self.banned,
        }
    }
}

fn read_list(dir: &Path, kind: ListKind) -> Result<Vec<PlayerEntry>, String> {
    let path = dir.join(kind.file_name());
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err.to_string()),
    };
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let raw: Vec<RawEntry> = serde_json::from_str(&text).map_err(|err| err.to_string())?;
    Ok(raw
        .into_iter()
        .filter_map(|entry| {
            let name = entry.name?.trim().to_string();
            if name.is_empty() {
                return None;
            }
            Some(PlayerEntry {
                name,
                uuid: entry.uuid.unwrap_or_default(),
            })
        })
        .collect())
}

/// Minecraft usernames are 3 to 16 characters: letters, digits or underscore.
pub fn valid_name(name: &str) -> bool {
    (3..=16).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_minecraft_rules() {
        assert!(valid_name("Steve_01"));
        assert!(valid_name("abc"));
        assert!(!valid_name("ab"));
        assert!(!valid_name("this_name_is_too_long"));
        assert!(!valid_name("bad name"));
        assert!(!valid_name("semi;colon"));
    }

    #[test]
    fn missing_files_are_empty_and_entries_without_name_are_skipped() {
        let dir = std::env::temp_dir().join(format!("aether-players-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("ops.json"),
            r#"[{"uuid":"u1","name":"Alice","level":4},{"uuid":"u2"}]"#,
        )
        .unwrap();
        let lists = PlayerLists::load(&dir);
        assert_eq!(lists.ops, vec![PlayerEntry { name: "Alice".into(), uuid: "u1".into() }]);
        assert!(lists.whitelist.is_empty());
        assert!(lists.error.is_none());
        std::fs::remove_dir_all(&dir).ok();
    }
}
