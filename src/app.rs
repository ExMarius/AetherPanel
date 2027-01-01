//! Application state and the eframe entry point. The UI thread only reads
//! events from the runtime and sends commands back to it.

use std::{collections::VecDeque, path::PathBuf};

use crossbeam_channel::{Receiver, Sender};
use eframe::egui;
use tokio::sync::mpsc;

use crate::{
    config::{AppConfig, AppPaths, build_create_request, load_server_config},
    models::*,
    server_manager,
    ui::{
        console::{self, LogEntry},
        create_server::CreateDialog,
        folder_picker::FolderPicker,
        theme,
    },
};

const EVENT_CHANNEL_CAPACITY: usize = 16_384;

/// Tab selected in the main area of a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerTab {
    Console,
    Files,
    Users,
    Players,
    Backups,
    Startup,
    Settings,
    Activity,
    Community,
}

/// State of the Files tab for the selected server.
#[derive(Debug, Default)]
pub struct FileBrowserState {
    pub server_id: Option<ServerId>,
    pub rel: String,
    pub entries: Vec<FileEntry>,
    pub loading: bool,
    pub error: Option<String>,
    /// Entry waiting for the delete confirmation popup.
    pub pending_delete: Option<FileEntry>,
    /// Name typed for the next new folder.
    pub new_folder: String,
    /// Entry being renamed inline: (relative path, new name being typed).
    pub renaming: Option<(String, String)>,
    /// Entries ticked in the table (relative paths).
    pub selected: std::collections::BTreeSet<String>,
    /// Destination folder typed for moving the selection (empty = server folder).
    pub move_to: String,
    /// Archive name typed for zipping the selection.
    pub archive_name: String,
    /// Selected entries waiting for the bulk delete confirmation.
    pub pending_bulk_delete: Option<Vec<String>>,
}

/// State of the built-in text editor window.
#[derive(Debug, Clone)]
pub struct FileEditorState {
    pub server_id: ServerId,
    pub rel: String,
    pub content: String,
    pub original: String,
    pub loading: bool,
    pub saving: bool,
    pub error: Option<String>,
    pub status: Option<String>,
}

/// UI side state of one server.
pub struct ServerUi {
    pub id: ServerId,
    pub dir: PathBuf,
    pub config: ServerConfig,
    pub status: ServerStatus,
    pub cpu_percent: f32,
    pub ram_bytes: u64,
    pub logs: VecDeque<LogEntry>,
    pub input: String,
    pub history: Vec<String>,
    pub history_index: Option<usize>,
    pub tab: ServerTab,
    /// Operators, whitelist and banned players, refreshed while the Players tab is open.
    pub players: crate::players::PlayerLists,
    /// Text filter of the console (case-insensitive substring).
    pub console_filter: String,
    /// Show only warning and error lines in the console.
    pub console_warnings_only: bool,
    /// Recent events of this server (status changes, commands), newest last.
    pub activity: VecDeque<String>,
    /// Startup form being edited. None means it is reloaded from the config.
    pub startup_form: Option<crate::ui::server_pages::StartupForm>,
    /// Backups of this server, newest first.
    pub backups: Vec<crate::backups::BackupInfo>,
    /// True once a list was requested, so the tab asks only once when opened.
    pub backups_requested: bool,
    /// A backup is being created, restored or deleted.
    pub backup_busy: bool,
    pub backup_error: Option<String>,
    /// Backup waiting for the second click that confirms a restore.
    pub pending_restore: Option<String>,
    /// When the server last went from Offline to Starting. None while offline.
    pub started_at: Option<std::time::Instant>,
    /// Size of the server folder, measured in the background. None until the first measurement.
    pub disk_bytes: Option<u64>,
    /// Recent CPU percentages, oldest first, for the live graph.
    pub cpu_history: VecDeque<f32>,
    /// Recent RAM use in MB, oldest first, for the live graph.
    pub ram_history: VecDeque<f32>,
    /// Name typed in the Settings rename field.
    pub settings_name: String,
    /// Name typed to confirm deletion.
    pub delete_confirm: String,
    /// Keep the backups when the server is deleted.
    pub keep_backups: bool,
}

/// Samples kept for the live graphs (about one per resource update).
pub const GRAPH_POINTS: usize = 120;

/// Activity lines kept per server.
pub const ACTIVITY_LIMIT: usize = 200;

/// Current UTC time as HH:MM:SS, for activity lines.
pub fn utc_clock() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let day = secs % 86_400;
    format!("{:02}:{:02}:{:02} UTC", day / 3600, (day / 60) % 60, day % 60)
}

impl ServerUi {
    /// Adds one line to the activity list of this server.
    pub fn record(&mut self, text: impl Into<String>) {
        self.activity.push_back(format!("{}  {}", utc_clock(), text.into()));
        while self.activity.len() > ACTIVITY_LIMIT {
            self.activity.pop_front();
        }
    }
}

impl ServerUi {
    fn new(id: ServerId, dir: PathBuf, config: ServerConfig) -> Self {
        Self {
            id,
            dir,
            config,
            status: ServerStatus::Offline,
            cpu_percent: 0.0,
            ram_bytes: 0,
            logs: VecDeque::new(),
            input: String::new(),
            history: Vec::new(),
            history_index: None,
            tab: ServerTab::Console,
            players: Default::default(),
            console_filter: String::new(),
            console_warnings_only: false,
            activity: VecDeque::new(),
            startup_form: None,
            backups: Vec::new(),
            backups_requested: false,
            backup_busy: false,
            backup_error: None,
            pending_restore: None,
            started_at: None,
            disk_bytes: None,
            cpu_history: VecDeque::new(),
            ram_history: VecDeque::new(),
            settings_name: String::new(),
            delete_confirm: String::new(),
            keep_backups: true,
        }
    }

    /// Adds one resource sample to the graphs.
    pub fn push_sample(&mut self, cpu_percent: f32, ram_bytes: u64) {
        let ram_mb = ram_bytes as f32 / 1_048_576.0;
        self.cpu_history.push_back(cpu_percent);
        self.ram_history.push_back(ram_mb);
        while self.cpu_history.len() > GRAPH_POINTS {
            self.cpu_history.pop_front();
        }
        while self.ram_history.len() > GRAPH_POINTS {
            self.ram_history.pop_front();
        }
    }
}

/// Background creation in progress.
pub struct CreatingState {
    pub request_id: u64,
    pub name: String,
    pub progress: String,
}

pub struct AetherApp {
    pub paths: AppPaths,
    pub app_config: AppConfig,
    pub cmd_tx: mpsc::UnboundedSender<UiCommand>,
    events_rx: Receiver<DaemonEvent>,
    pub servers: Vec<ServerUi>,
    pub selected: Option<ServerId>,
    pub create_dialog: Option<CreateDialog>,
    pub folder_picker: Option<FolderPicker>,
    pub creating: Option<CreatingState>,
    /// Shows the global remote access page instead of a server.
    pub remote_page: bool,
    /// Empty start screen shows the friend guide (step by step) instead of the two buttons.
    pub friend_guide: bool,
    /// A server on a friend's panel, opened from the sidebar: (host pubkey, server id on the host).
    pub selected_remote: Option<(String, String)>,
    /// Console command being typed for the open friend's server.
    pub remote_command: String,
    /// Last status poll of the open friend's server page.
    pub remote_last_poll: Option<std::time::Instant>,
    /// Last background server-list poll of the shared panels.
    remote_last_list_poll: Option<std::time::Instant>,
    /// Local login: the panel is hidden until the user unlocks it.
    pub login: crate::ui::login::LoginState,
    /// Where the local account is stored (`<data>/login.json`).
    pub login_path: PathBuf,
    /// Bundled background texture, if it could be loaded.
    background: Option<egui::TextureHandle>,
    pending_create: Option<CreateRequest>,
    next_request_id: u64,
    shutdown_sent: bool,
    /// Files tab state.
    pub file_browser: FileBrowserState,
    /// Open text editor window.
    pub editor: Option<FileEditorState>,
    /// Server shown in the "Java 25 required" popup.
    pub java_prompt: Option<ServerId>,
    /// Java 25 download/extract progress: (fraction, text).
    pub java_progress: Option<(Option<f32>, String)>,
    /// Newer release found by the auto-updater.
    pub update_available: Option<UpdateInfo>,
    /// True while the update confirmation popup is open.
    pub update_confirm: bool,
    /// Update download progress: (fraction, text).
    pub update_progress: Option<(Option<f32>, String)>,
    /// Last update error, shown in the sidebar.
    pub update_error: Option<String>,
    /// New binary installed: the app restarts on the next logic pass.
    update_ready: Option<String>,
    /// DuckDNS form buffers (Community tab), persisted in config.toml.
    pub ddns_token_text: String,
    pub ddns_domains_text: String,
    pub ddns_status: Option<String>,
    /// Owner-operated Cloudflare DDNS form buffers (Community tab).
    pub cf_token_text: String,
    pub cf_zone_text: String,
    pub cf_domain_text: String,
    /// Static-relay form buffers (Community tab).
    pub relay_host_text: String,
    pub relay_token_text: String,
    pub relay_tunnel_text: String,
    pub relay_public_text: String,
    /// playit.gg form buffers (Community tab).
    pub playit_secret_text: String,
    pub playit_address_text: String,
    /// Free panel-tunnel service form buffers (Community tab).
    pub tunnel_enabled: bool,
    pub tunnel_relays_text: String,
}

impl AetherApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        let background = theme::load_background(&cc.egui_ctx);

        let paths = AppPaths::discover();
        if let Err(err) = paths.ensure() {
            tracing::warn!("{err:#}");
        }
        let app_config = AppConfig::load(&paths.config_file);
        let login_path = paths.data_dir.join("login.json");
        let profile_path = paths.data_dir.join("profile.json");
        let login_account = crate::auth::load(&login_path);

        let (event_tx, events_rx): (Sender<DaemonEvent>, Receiver<DaemonEvent>) =
            crossbeam_channel::bounded(EVENT_CHANNEL_CAPACITY);
        let sink = EventSink::new(cc.egui_ctx.clone(), event_tx);
        let cmd_tx = server_manager::spawn(sink, paths.data_dir.clone());

        // One asynchronous update check at startup; never blocks the UI.
        let _ = cmd_tx.send(UiCommand::CheckUpdate);

        let mut servers = Vec::new();
        for dir in &app_config.servers {
            match load_server_config(dir) {
                Ok(config) => servers.push(ServerUi::new(id_from_path(dir), dir.clone(), config)),
                Err(err) => tracing::warn!("skipping server at {}: {err:#}", dir.display()),
            }
        }
        let selected = servers.first().map(|server| server.id.clone());

        let ddns_token_text = app_config.ddns_token.clone().unwrap_or_default();
        let ddns_domains_text = app_config.ddns_domains.clone().unwrap_or_default();
        let cf_token_text = app_config.cf_token.clone().unwrap_or_default();
        let cf_zone_text = app_config.cf_zone_id.clone().unwrap_or_default();
        let cf_domain_text = app_config.cf_domain.clone().unwrap_or_default();
        let relay_host_text = app_config.relay_host.clone().unwrap_or_default();
        let relay_token_text = app_config.relay_token.clone().unwrap_or_default();
        let relay_tunnel_text = app_config
            .relay_tunnel_port
            .map(|port| port.to_string())
            .unwrap_or_else(|| crate::static_relay::DEFAULT_TUNNEL_PORT.to_string());
        let relay_public_text = app_config
            .relay_public_port
            .map(|port| port.to_string())
            .unwrap_or_default();
        let playit_secret_text = app_config.playit_secret_key.clone().unwrap_or_default();
        let playit_address_text = app_config.playit_address.clone().unwrap_or_default();
        let tunnel_enabled = app_config.tunnel_enabled.unwrap_or(true);
        let tunnel_relays_text = app_config.tunnel_relays.join(", ");

        Self {
            paths,
            app_config,
            cmd_tx,
            events_rx,
            servers,
            selected,
            create_dialog: None,
            folder_picker: None,
            creating: None,
            remote_page: false,
            friend_guide: false,
            selected_remote: None,
            remote_command: String::new(),
            remote_last_poll: None,
            remote_last_list_poll: None,
            login: crate::ui::login::LoginState::new(login_account, &profile_path),
            login_path,
            background,
            pending_create: None,
            next_request_id: 1,
            shutdown_sent: false,
            file_browser: FileBrowserState::default(),
            editor: None,
            java_prompt: None,
            java_progress: None,
            update_available: None,
            update_confirm: false,
            update_progress: None,
            update_error: None,
            update_ready: None,
            ddns_token_text,
            ddns_domains_text,
            ddns_status: None,
            cf_token_text,
            cf_zone_text,
            cf_domain_text,
            relay_host_text,
            relay_token_text,
            relay_tunnel_text,
            relay_public_text,
            playit_secret_text,
            playit_address_text,
            tunnel_enabled,
            tunnel_relays_text,
        }
    }

    pub fn open_create_dialog(&mut self) {
        if self.creating.is_some() {
            return;
        }
        self.create_dialog = Some(CreateDialog::new(&self.paths.default_servers_dir));
        self.folder_picker = None;
    }

    /// Validate the dialog and send the creation request to the runtime.
    pub fn submit_create(&mut self) {
        let Some(dialog) = self.create_dialog.as_ref() else {
            return;
        };

        match build_create_request(
            &dialog.name,
            dialog.ram_mb,
            dialog.port,
            &dialog.base_dir,
            dialog.server_type,
            dialog.aikar_flags,
            &dialog.java_path,
        ) {
            Ok(request) => {
                let request_id = self.next_request_id;
                self.next_request_id += 1;
                let name = request.name.clone();

                self.pending_create = Some(request.clone());
                self.creating = Some(CreatingState {
                    request_id,
                    name,
                    progress: "Preparing...".to_string(),
                });
                self.create_dialog = None;
                self.folder_picker = None;
                let _ = self
                    .cmd_tx
                    .send(UiCommand::CreateServer { request_id, request });
            }
            Err(message) => {
                if let Some(dialog) = self.create_dialog.as_mut() {
                    dialog.error = Some(message);
                }
            }
        }
    }

    fn server_mut(&mut self, id: &str) -> Option<&mut ServerUi> {
        self.servers.iter_mut().find(|server| server.id == id)
    }

    fn push_log(&mut self, id: &str, line: String) {
        if let Some(server) = self.server_mut(id) {
            console::push_log(&mut server.logs, line);
        }
    }

    fn on_server_created(
        &mut self,
        request_id: u64,
        dir: PathBuf,
        config: ServerConfig,
        warning: Option<String>,
    ) {
        if self.creating.as_ref().map(|state| state.request_id) == Some(request_id) {
            self.creating = None;
            self.pending_create = None;
        }

        let id = id_from_path(&dir);
        if let Some(existing) = self.servers.iter_mut().find(|server| server.id == id) {
            existing.dir = dir.clone();
            existing.config = config;
            existing.status = ServerStatus::Offline;
        } else {
            self.servers
                .push(ServerUi::new(id.clone(), dir.clone(), config));
        }

        self.selected = Some(id.clone());
        self.remote_page = false;

        if self.app_config.add_server(&dir) {
            if let Err(err) = self.app_config.save(&self.paths.config_file) {
                tracing::error!("cannot save app config: {err:#}");
            }
        }

        if let Some(warning) = warning {
            self.push_log(&id, format!("[Aether] WARNING {warning}"));
        }
        self.push_log(&id, "[Aether] Server created.".to_string());
    }

    fn on_create_failed(&mut self, request_id: u64, error: String) {
        if self.creating.as_ref().map(|state| state.request_id) == Some(request_id) {
            self.creating = None;
        }
        if let Some(request) = self.pending_create.take() {
            self.create_dialog = Some(CreateDialog::from_request(&request, error));
        }
    }

    /// Asks the runtime for the current folder listing of one server, if its Files tab is open.
    fn refresh_file_list(&mut self, id: &ServerId) {
        if self.file_browser.server_id.as_deref() == Some(id.as_str()) {
            self.file_browser.loading = true;
            let rel = self.file_browser.rel.clone();
            if let Some(server) = self.servers.iter().find(|server| server.id == *id) {
                let _ = self.cmd_tx.send(UiCommand::ListFiles {
                    id: id.clone(),
                    dir: server.dir.clone(),
                    rel,
                });
            }
        }
    }

    fn handle_event(&mut self, event: DaemonEvent) {
        match event {
            DaemonEvent::Log { id, line } => self.push_log(&id, line),
            DaemonEvent::Status { id, status } => {
                if let Some(server) = self.server_mut(&id) {
                    if server.status != status {
                        server.record(format!("Status: {}", status.label()));
                    }
                    if status == ServerStatus::Offline {
                        server.started_at = None;
                    } else if server.status == ServerStatus::Offline {
                        server.started_at = Some(std::time::Instant::now());
                    }
                    server.status = status;
                }
            }
            DaemonEvent::Resources {
                id,
                cpu_percent,
                ram_bytes,
            } => {
                if let Some(server) = self.server_mut(&id) {
                    server.cpu_percent = cpu_percent;
                    server.ram_bytes = ram_bytes;
                    server.push_sample(cpu_percent, ram_bytes);
                }
            }
            DaemonEvent::Error { id, message } => {
                tracing::warn!("{message}");
                self.push_log(&id, format!("[Aether] ERROR {message}"));
            }
            DaemonEvent::CreateProgress {
                request_id,
                message,
            } => {
                if let Some(creating) = self.creating.as_mut() {
                    if creating.request_id == request_id {
                        creating.progress = message;
                    }
                }
            }
            DaemonEvent::ServerCreated {
                request_id,
                dir,
                config,
                warning,
            } => self.on_server_created(request_id, dir, config, warning),
            DaemonEvent::CreateFailed { request_id, error } => {
                self.on_create_failed(request_id, error)
            }
            DaemonEvent::JavaMissing { id } | DaemonEvent::JavaTooOld { id } => {
                if self.java_progress.is_none() && self.servers.iter().any(|s| s.id == id) {
                    self.java_prompt = Some(id);
                }
            }
            DaemonEvent::JavaProgress {
                id,
                fraction,
                text,
            } => {
                if self.java_progress.is_some() && self.servers.iter().any(|s| s.id == id) {
                    self.java_progress = Some((fraction, text));
                }
            }
            DaemonEvent::JavaInstalled { id, config } => {
                self.java_prompt = None;
                self.java_progress = None;
                if let Some(server) = self.server_mut(&id) {
                    server.config = config;
                }
            }
            DaemonEvent::JavaInstallFailed { id, message } => {
                self.java_progress = None;
                self.push_log(
                    &id,
                    format!("[Aether] ERROR Java 25 install failed: {message}"),
                );
            }
            DaemonEvent::FilesListed { id, rel, entries } => {
                if self.file_browser.server_id.as_deref() == Some(id.as_str()) {
                    self.file_browser.rel = rel;
                    self.file_browser.entries = entries;
                    self.file_browser.loading = false;
                    self.file_browser.error = None;
                }
            }
            DaemonEvent::FileContent { id, rel, content } => {
                if let Some(editor) = self.editor.as_mut() {
                    if editor.server_id == id && editor.rel == rel {
                        editor.content = content.clone();
                        editor.original = content;
                        editor.loading = false;
                        editor.error = None;
                    }
                }
            }
            DaemonEvent::FileSaved { id, rel } => {
                if let Some(editor) = self.editor.as_mut() {
                    if editor.server_id == id && editor.rel == rel {
                        editor.saving = false;
                        editor.original = editor.content.clone();
                        editor.error = None;
                        editor.status = Some("Saved.".to_string());
                    }
                }
            }
            DaemonEvent::FileDeleted { id } => {
                if self.editor.as_ref().is_some_and(|editor| editor.server_id == id) {
                    self.editor = None;
                }
                self.refresh_file_list(&id);
            }
            DaemonEvent::FileChanged { id } => {
                self.refresh_file_list(&id);
            }
            DaemonEvent::BackupsListed { id, backups } => {
                if let Some(server) = self.server_mut(&id) {
                    server.backups = backups;
                }
            }
            DaemonEvent::BackupDone { id, message } => {
                let mut dir = None;
                if let Some(server) = self.server_mut(&id) {
                    server.record(message);
                    server.backup_busy = false;
                    server.backup_error = None;
                    server.pending_restore = None;
                    dir = Some(server.dir.clone());
                }
                if let Some(dir) = dir {
                    let _ = self.cmd_tx.send(UiCommand::ListBackups { id, dir });
                }
            }
            DaemonEvent::ServerDeleted { id } => {
                self.servers.retain(|server| server.id != id);
                if self.selected.as_ref() == Some(&id) {
                    self.selected = None;
                }
                if self.file_browser.server_id.as_ref() == Some(&id) {
                    self.file_browser = Default::default();
                }
            }
            DaemonEvent::BackupFailed { id, message } => {
                if let Some(server) = self.server_mut(&id) {
                    server.record(format!("ERROR {message}"));
                    server.backup_busy = false;
                    server.backup_error = Some(message);
                    server.pending_restore = None;
                }
            }
            DaemonEvent::FileError { id, message } => {
                let mut handled = false;
                if let Some(editor) = self.editor.as_mut() {
                    if editor.server_id == id {
                        editor.loading = false;
                        editor.saving = false;
                        editor.error = Some(message.clone());
                        handled = true;
                    }
                }
                if !handled && self.file_browser.server_id.as_deref() == Some(id.as_str()) {
                    self.file_browser.loading = false;
                    self.file_browser.error = Some(message);
                }
            }
            DaemonEvent::UpdateAvailable { info } => {
                self.update_available = Some(info);
                self.update_error = None;
            }
            DaemonEvent::UpdateProgress { fraction, text } => {
                self.update_progress = Some((fraction, text));
            }
            DaemonEvent::UpdateReady { version } => {
                self.update_progress = None;
                self.update_ready = Some(version);
            }
            DaemonEvent::UpdateFailed { message } => {
                self.update_progress = None;
                self.update_error = Some(message);
            }
        }
    }
}

impl eframe::App for AetherApp {
    /// Called before every pass. Draining events here keeps the UI state fresh
    /// even when the window is hidden.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(event) = self.events_rx.try_recv() {
            self.handle_event(event);
        }

        // Folder sizes are measured in the background; results arrive here.
        let folders: Vec<(ServerId, PathBuf)> = self
            .servers
            .iter()
            .map(|server| (server.id.clone(), server.dir.clone()))
            .collect();
        crate::disk_usage::tick(&folders);
        for (id, bytes) in crate::disk_usage::drain() {
            if let Some(server) = self.server_mut(&id) {
                server.disk_bytes = Some(bytes);
            }
        }

        // Remote guests can browse files of every listed server, even offline ones.
        let listed: Vec<_> = self
            .servers
            .iter()
            .map(|server| (server.id.clone(), server.config.name.clone(), server.dir.clone()))
            .collect();
        crate::remote_access::sync_servers(&listed);

        // Keep friends' server lists fresh in the background, so their
        // servers show in the sidebar (and shared panels stop saying
        // "not answering") even before the Remote access page is opened.
        let list_due = self
            .remote_last_list_poll
            .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(5));
        if list_due {
            self.remote_last_list_poll = Some(std::time::Instant::now());
            for panel in crate::remote_access::shared_panels() {
                if !crate::remote_access::view(&panel.host).busy {
                    crate::remote_access::request(&panel.host, "list", "", "");
                }
            }
        }

        // The executable was replaced: start the new binary and close this one.
        if self.update_ready.take().is_some() {
            match std::env::current_exe() {
                Ok(exe) => match std::process::Command::new(&exe).spawn() {
                    Ok(_) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                    Err(err) => {
                        self.update_error =
                            Some(format!("Cannot restart AetherPanel automatically: {err}"));
                    }
                },
                Err(err) => {
                    self.update_error = Some(format!("Cannot find the AetherPanel executable: {err}"));
                }
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if !self.login.unlocked {
            let path = self.login_path.clone();
            crate::ui::login::show(ui, &mut self.login, &path);
            return;
        }
        let ctx = ui.ctx().clone();

        // Background first, so the sidebar and the page are drawn on top of it.
        if let Some(texture) = self.background.clone() {
            theme::paint_background(ui.ctx(), &texture);
        }

        // Wide windows get the mockup's 1920 spacing, smaller ones the 1180 one.
        let wide = ui.ctx().content_rect().width() > 1400.0;
        egui::Panel::left("aether_sidebar")
            .resizable(false)
            .exact_size(if wide { 264.0 } else { 236.0 })
            .show_separator_line(true)
            .frame(
                egui::Frame::new()
                    .fill(theme::sidebar_bg())
                    .inner_margin(egui::Margin::symmetric(12, 16)),
            )
            .show(ui, |ui| {
                crate::ui::sidebar::show(ui, self);
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(if self.background.is_some() { egui::Color32::TRANSPARENT } else { theme::BG_MAIN })
                    .inner_margin(if wide {
                        egui::Margin::symmetric(26, 22)
                    } else {
                        egui::Margin::symmetric(18, 14)
                    }),
            )
            .show(ui, |ui| {
                crate::ui::server_view::show(ui, self);
            });

        crate::ui::create_server::show(&ctx, self);
        crate::ui::folder_picker::show(&ctx, self);
        crate::ui::dialogs::show(&ctx, self);
        crate::ui::files::show_editor(&ctx, self);
        crate::ui::files::show_delete_confirm(&ctx, self);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if !self.shutdown_sent {
            self.shutdown_sent = true;
            let _ = self.cmd_tx.send(UiCommand::ShutdownAll);
        }
    }
}
