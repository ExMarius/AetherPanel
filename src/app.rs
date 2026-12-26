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
        let cmd_tx = server_manager::spawn(sink);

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
            DaemonEvent::Status { id, status } => {
                if let Some(server) = self.server_mut(&id) {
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
        }
    }
}

impl eframe::App for AetherApp {
    /// Called before every pass. Draining events here keeps the UI state fresh
    /// even when the window is hidden.
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(event) = self.events_rx.try_recv() {
            self.handle_event(event);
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
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if !self.shutdown_sent {
            self.shutdown_sent = true;
            let _ = self.cmd_tx.send(UiCommand::ShutdownAll);
        }
    }
}
