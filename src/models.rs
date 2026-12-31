//! Shared data types that cross the UI <-> async runtime boundary.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Stable identifier of a server: the full path of its folder.
pub type ServerId = String;

pub fn id_from_path(path: &Path) -> ServerId {
    path.to_string_lossy().into_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ServerType {
    /// Downloads the latest PaperMC build as `server.jar`.
    Paper,
    /// Only creates the base structure (`eula.txt`, `server.properties`).
    #[default]
    Basic,
}

impl ServerType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Paper => "Paper",
            Self::Basic => "Basic",
        }
    }
}

fn default_ram_mb() -> u64 {
    2048
}

fn default_java_path() -> String {
    "java".to_string()
}

fn default_jar_file() -> String {
    "server.jar".to_string()
}

fn default_port() -> u16 {
    25565
}

/// One entry shown in the Files tab of a server.
#[derive(Debug, Clone)]
pub struct FileEntry {
    pub name: String,
    /// Path relative to the server folder, using `/` between parts.
    pub rel: String,
    pub is_dir: bool,
    pub size: u64,
    /// Last change, in seconds since 1970 (UTC). None when the system does not report it.
    pub modified: Option<u64>,
}

/// A newer GitHub release found by the auto-updater.
#[derive(Debug, Clone)]
pub struct UpdateInfo {
    /// Version without the leading `v`, e.g. `0.3.0`.
    pub version: String,
    pub url: String,
}

/// Persisted per server in `<server folder>/server.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    pub name: String,
    #[serde(default = "default_ram_mb")]
    pub ram_mb: u64,
    #[serde(default = "default_java_path")]
    pub java_path: String,
    #[serde(default = "default_jar_file")]
    pub jar_file: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub aikar_flags: bool,
    #[serde(default)]
    pub extra_args: Vec<String>,
    #[serde(default)]
    pub server_type: ServerType,
    #[serde(default)]
    pub mc_version: Option<String>,
    #[serde(default)]
    pub paper_build: Option<u32>,
    /// Public listing for other AetherPanel users. Off by default.
    #[serde(default)]
    pub community_publish: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            name: "Minecraft Server".to_string(),
            ram_mb: default_ram_mb(),
            java_path: default_java_path(),
            jar_file: default_jar_file(),
            port: default_port(),
            aikar_flags: false,
            extra_args: Vec::new(),
            server_type: ServerType::Basic,
            mc_version: None,
            paper_build: None,
            community_publish: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerStatus {
    Offline,
    Starting,
    Online,
    Stopping,
}

impl ServerStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Offline => "Offline",
            Self::Starting => "Starting",
            Self::Online => "Online",
            Self::Stopping => "Stopping",
        }
    }

    /// True while a Java process exists for this server.
    pub fn is_running(self) -> bool {
        !matches!(self, Self::Offline)
    }

    /// True when console commands can be delivered to stdin.
    pub fn accepts_commands(self) -> bool {
        matches!(self, Self::Starting | Self::Online)
    }
}

/// Parameters for creating a new server, sent from the UI to the runtime.
#[derive(Debug, Clone)]
pub struct CreateRequest {
    pub name: String,
    pub ram_mb: u64,
    pub port: u16,
    /// Parent folder. The server gets its own subfolder `<base_dir>/<slug>`.
    pub base_dir: PathBuf,
    pub server_type: ServerType,
    pub aikar_flags: bool,
    pub java_path: String,
}

/// Commands sent from the UI thread to the server manager actor.
#[derive(Debug, Clone)]
pub enum UiCommand {
    Start {
        id: ServerId,
        dir: PathBuf,
        config: ServerConfig,
    },
    Restart {
        id: ServerId,
        dir: PathBuf,
        config: ServerConfig,
    },
    Stop {
        id: ServerId,
    },
    Kill {
        id: ServerId,
    },
    SendCommand {
        id: ServerId,
        line: String,
    },
    /// Turns public listing on or off for one server and saves it in server.toml.
    /// Lists the zip backups of one server.
    ListBackups {
        id: ServerId,
        dir: PathBuf,
    },
    /// Creates a zip backup of the server folder. The server must be stopped.
    CreateBackup {
        id: ServerId,
        dir: PathBuf,
    },
    DeleteBackup {
        id: ServerId,
        dir: PathBuf,
        name: String,
    },
    /// Replaces the server folder with a backup. The server must be stopped.
    RestoreBackup {
        id: ServerId,
        dir: PathBuf,
        name: String,
    },
    /// Saves the Startup settings to server.toml. They apply on the next start.
    SaveStartup {
        id: ServerId,
        dir: PathBuf,
        config: ServerConfig,
    },
    SetCommunityPublish {
        id: ServerId,
        dir: PathBuf,
        enabled: bool,
    },
    CreateServer {
        request_id: u64,
        request: CreateRequest,
    },
    /// Download a portable Java 25 JRE, save its path and start the server.
    InstallJavaAndStart {
        id: ServerId,
        dir: PathBuf,
        config: ServerConfig,
    },
    ListFiles {
        id: ServerId,
        dir: PathBuf,
        rel: String,
    },
    DeletePath {
        id: ServerId,
        dir: PathBuf,
        rel: String,
    },
    CreateFolder {
        id: ServerId,
        dir: PathBuf,
        rel: String,
        name: String,
    },
    RenamePath {
        id: ServerId,
        dir: PathBuf,
        rel: String,
        new_name: String,
    },
    /// Copies files dropped onto the Files tab into `rel` (a folder inside the server).
    CopyIntoFolder {
        id: ServerId,
        dir: PathBuf,
        rel: String,
        sources: Vec<PathBuf>,
    },
    ReadFile {
        id: ServerId,
        dir: PathBuf,
        rel: String,
    },
    WriteFile {
        id: ServerId,
        dir: PathBuf,
        rel: String,
        content: String,
    },
    /// Ask GitHub for a newer release (runs once at startup).
    CheckUpdate,
    /// Download the new executable, replace this binary and close the app.
    InstallUpdate {
        url: String,
        version: String,
    },
    ShutdownAll,
    /// Changes only the display name in server.toml. Backups, permissions and the folder stay.
    RenameServer {
        id: ServerId,
        dir: PathBuf,
        name: String,
    },
    /// Moves entries (relative paths) into a folder of the server. Existing names are kept.
    MovePaths {
        id: ServerId,
        dir: PathBuf,
        rels: Vec<String>,
        dest: String,
    },
    /// Zips entries into one archive in `parent`. The archive is never overwritten.
    ArchivePaths {
        id: ServerId,
        dir: PathBuf,
        rels: Vec<String>,
        parent: String,
        name: String,
    },
    /// Deletes the server folder. Refused while the server runs. Backups are removed only
    /// when `delete_backups` is true.
    DeleteServer {
        id: ServerId,
        dir: PathBuf,
        delete_backups: bool,
    },
}

/// Events sent from the async runtime back to the UI thread.
#[derive(Debug, Clone)]
pub enum DaemonEvent {
    Log {
        id: ServerId,
        line: String,
    },
    Status {
        id: ServerId,
        status: ServerStatus,
    },
    Resources {
        id: ServerId,
        cpu_percent: f32,
        ram_bytes: u64,
    },
    CreateProgress {
        request_id: u64,
        message: String,
    },
    ServerCreated {
        request_id: u64,
        dir: PathBuf,
        config: ServerConfig,
        warning: Option<String>,
    },
    CreateFailed {
        request_id: u64,
        error: String,
    },
    Error {
        id: ServerId,
        message: String,
    },
    /// No usable Java was found: the UI shows the install prompt.
    JavaMissing {
        id: ServerId,
    },
    /// The console reported that this server needs Java 25 or above.
    JavaTooOld {
        id: ServerId,
    },
    JavaProgress {
        id: ServerId,
        fraction: Option<f32>,
        text: String,
    },
    JavaInstalled {
        id: ServerId,
        config: ServerConfig,
    },
    JavaInstallFailed {
        id: ServerId,
        message: String,
    },
    FilesListed {
        id: ServerId,
        rel: String,
        entries: Vec<FileEntry>,
    },
    FileContent {
        id: ServerId,
        rel: String,
        content: String,
    },
    FileSaved {
        id: ServerId,
        rel: String,
    },
    FileDeleted {
        id: ServerId,
    },
    /// A folder was created, renamed or filled: the list is refreshed, the editor stays open.
    FileChanged {
        id: ServerId,
    },
    BackupsListed {
        id: ServerId,
        backups: Vec<crate::backups::BackupInfo>,
    },
    /// A backup was created, deleted or restored. `message` goes to the activity list.
    BackupDone {
        id: ServerId,
        message: String,
    },
    BackupFailed {
        id: ServerId,
        message: String,
    },
    /// The server folder was deleted: remove it from the list.
    ServerDeleted {
        id: ServerId,
    },
    FileError {
        id: ServerId,
        message: String,
    },
    UpdateAvailable {
        info: UpdateInfo,
    },
    UpdateProgress {
        fraction: Option<f32>,
        text: String,
    },
    UpdateReady {
        version: String,
    },
    UpdateFailed {
        message: String,
    },
}

/// Sends an event to the UI thread and wakes egui so it repaints.
///
/// The channel is bounded: if the UI is very slow and the buffer is full,
/// log events are dropped instead of growing RAM without limit.
#[derive(Clone)]
pub struct EventSink {
    tx: crossbeam_channel::Sender<DaemonEvent>,
    ctx: egui::Context,
}

impl EventSink {
    pub fn new(ctx: egui::Context, tx: crossbeam_channel::Sender<DaemonEvent>) -> Self {
        Self { tx, ctx }
    }

    pub fn emit(&self, event: DaemonEvent) {
        crate::remote_access::observe(&event);
        let _ = self.tx.try_send(event);
        self.ctx.request_repaint();
    }
}
