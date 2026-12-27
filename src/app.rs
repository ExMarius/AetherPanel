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
    pub community_invite: Option<String>,
    pub community_loading: bool,
    pub community_auto_started: bool,
    pub community_error: Option<String>,
    pub direct_address: Option<String>,
    pub direct_loading: bool,
    pub direct_error: Option<String>,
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
            community_invite: None,
            community_loading: false,
            community_auto_started: false,
            community_error: None,
            direct_address: None,
            direct_loading: false,
            direct_error: None,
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
}

impl AetherApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);

        let paths = AppPaths::discover();
        if let Err(err) = paths.ensure() {
            tracing::warn!("{err:#}");
        }
        let app_config = AppConfig::load(&paths.config_file);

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

    fn handle_event(&mut self, event: DaemonEvent) {
        match event {
            DaemonEvent::Log { id, line } => self.push_log(&id, line),
            DaemonEvent::CommunityInvite { id, address } => {
                if let Some(server) = self.server_mut(&id) {
                    server.community_invite = Some(address);
                    server.community_loading = false;
                    server.community_auto_started = true;
                    server.community_error = None;
                }
                self.push_log(&id, "[Community] Tailcat is ready.".to_string());
            }
            DaemonEvent::CommunityInviteError { id, message } => {
                if let Some(server) = self.server_mut(&id) {
                    server.community_invite = None;
                    server.community_loading = false;
                    server.community_auto_started = true;
                    server.community_error = Some(message.clone());
                }
                self.push_log(&id, format!("[Aether] ERROR {message}"));
            }
            DaemonEvent::CommunityInviteStopped { id } => {
                if let Some(server) = self.server_mut(&id) {
                    server.community_invite = None;
                    server.community_loading = false;
                    server.community_auto_started = true;
                    server.community_error = None;
                }
                self.push_log(&id, "[Community] Tailcat stopped.".to_string());
            }
            DaemonEvent::DirectAddress { id, address } => {
                if let Some(server) = self.server_mut(&id) {
                    server.direct_address = Some(address);
                    server.direct_loading = false;
                    server.direct_error = None;
                }
            }
            DaemonEvent::DirectError { id, message } => {
                if let Some(server) = self.server_mut(&id) {
                    server.direct_address = None;
                    server.direct_loading = false;
                    server.direct_error = Some(message.clone());
                    // The direct attempt stopped the Tailcat session. Return to
                    // the existing community flow when the attempt fails.
                    server.community_auto_started = false;
                }
                self.push_log(&id, format!("[Direct] ERROR {message}"));
            }
            DaemonEvent::DirectStopped { id } => {
                if let Some(server) = self.server_mut(&id) {
                    server.direct_address = None;
                    server.direct_loading = false;
                    server.direct_error = None;
                    server.community_auto_started = false;
                }
                self.push_log(&id, "[Direct] UPnP mapping stopped.".to_string());
            }
            DaemonEvent::Status { id, status } => {
                if let Some(server) = self.server_mut(&id) {
                    server.status = status;
                    if status == ServerStatus::Offline {
                        server.community_invite = None;
                        server.community_loading = false;
                        server.community_auto_started = false;
                        server.direct_address = None;
                        server.direct_loading = false;
                        server.direct_error = None;
                    }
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
                if self.file_browser.server_id.as_deref() == Some(id.as_str()) {
                    self.file_browser.loading = true;
                    let rel = self.file_browser.rel.clone();
                    if let Some(server) = self.servers.iter().find(|server| server.id == id) {
                        let _ = self.cmd_tx.send(UiCommand::ListFiles {
                            id: id.clone(),
                            dir: server.dir.clone(),
                            rel,
                        });
                    }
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

impl AetherApp {
    /// Publish each online server once per run. This runs independently of
    /// which tab is visible and also enables automatic LAN discovery.
    fn auto_publish_community_servers(&mut self) {
        let mut requests = Vec::new();
        for server in &mut self.servers {
            if server.status == ServerStatus::Online
                && !server.community_loading
                && server.community_invite.is_none()
                && !server.community_auto_started
                && !server.direct_loading
                && server.direct_address.is_none()
            {
                server.community_auto_started = true;
                server.community_loading = true;
                server.community_error = None;
                requests.push(UiCommand::CreateCommunityInvite {
                    id: server.id.clone(),
                    name: server.config.name.clone(),
                    port: server.config.port,
                });
            }
        }
        for request in requests {
            let _ = self.cmd_tx.send(request);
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
        self.auto_publish_community_servers();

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
        let ctx = ui.ctx().clone();

        egui::Panel::left("aether_sidebar")
            .resizable(false)
            .exact_size(284.0)
            .show_separator_line(true)
            .frame(
                egui::Frame::new()
                    .fill(theme::BG_PANEL)
                    .inner_margin(egui::Margin::symmetric(14, 14)),
            )
            .show(ui, |ui| {
                crate::ui::sidebar::show(ui, self);
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::BG_MAIN)
                    .inner_margin(egui::Margin::symmetric(20, 16)),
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
