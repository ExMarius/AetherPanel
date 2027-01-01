//! Async server manager. Owns the Java child processes, streams their console
//! output, samples CPU/RAM and creates new servers. It runs on the tokio
//! runtime; the egui thread only exchanges messages with it.

use std::{
    collections::HashMap,
    path::PathBuf,
    process::Stdio,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use sysinfo::{Pid, ProcessesToUpdate, System};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, Command},
    sync::mpsc,
    time::MissedTickBehavior,
};

use crate::{
    backups,
    config::{AIKAR_FLAGS, ZGC_FLAGS, save_server_config, slugify, write_base_files},
    files, java, nostr_publish,
    models::*,
    paper, update,
};

/// Milliseconds between two process exit checks.
const PROCESS_TICK: Duration = Duration::from_millis(250);
/// Seconds between two CPU/RAM samples.
const RESOURCE_TICK: Duration = Duration::from_secs(1);
/// Time a server gets to stop gracefully after the `stop` command.
const STOP_TIMEOUT: Duration = Duration::from_secs(20);

/// Start the manager task. Must be called inside a tokio runtime.
pub fn spawn(events: EventSink, data_dir: PathBuf) -> mpsc::UnboundedSender<UiCommand> {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    if let Err(err) = crate::remote_access::init(&data_dir, cmd_tx.clone()) {
        tracing::warn!("remote access is disabled: {err:#}");
        crate::remote_access::note_init_error(format!("{err:#}"));
    }
    tokio::spawn(async move {
        let mut manager = Manager::new(events, cmd_rx, data_dir);
        manager.run().await;
    });
    cmd_tx
}

/// Name and port of a saved server, for the public announcement.
fn config_name_or(dir: &PathBuf) -> String {
    crate::config::load_server_config(dir)
        .map(|config| config.name)
        .unwrap_or_else(|_| "Minecraft Server".to_string())
}

fn config_port_or(dir: &PathBuf) -> u16 {
    crate::config::load_server_config(dir)
        .map(|config| config.port)
        .unwrap_or(25565)
}

struct Running {
    child: Child,
    stdin: Option<ChildStdin>,
    pid: u32,
    stopping: bool,
    stopping_since: Option<Instant>,
    kill_sent: bool,
    java_outdated: bool,
}

enum InternalEvent {
    Log {
        id: ServerId,
        line: String,
    },
    /// The portable Java 25 runtime is ready: save it and start the server.
    JavaReady {
        id: ServerId,
        dir: PathBuf,
        config: ServerConfig,
        java_path: PathBuf,
    },
}

struct Manager {
    events: EventSink,
    cmd_rx: mpsc::UnboundedReceiver<UiCommand>,
    internal_tx: mpsc::UnboundedSender<InternalEvent>,
    internal_rx: mpsc::UnboundedReceiver<InternalEvent>,
    data_dir: PathBuf,
    running: HashMap<ServerId, Running>,
    restart_queue: HashMap<ServerId, (PathBuf, ServerConfig)>,
    nostr_announcers: HashMap<ServerId, (std::sync::Arc<nostr_publish::Announcer>, tokio::task::JoinHandle<()>)>,
    nostr_enabled: bool,
    nostr_relays: Vec<String>,
    /// Servers whose owner turned public listing on, with the name and port to announce.
    community_publish: HashMap<ServerId, (String, u16)>,
    /// Servers that printed "Done" and have not exited yet.
    online: std::collections::HashSet<ServerId>,
    system: Option<System>,
}

/// How often an online community server is re-announced on Nostr.
const NOSTR_ANNOUNCE_INTERVAL: Duration = Duration::from_secs(10);

impl Manager {
    fn new(
        events: EventSink,
        cmd_rx: mpsc::UnboundedReceiver<UiCommand>,
        data_dir: PathBuf,
    ) -> Self {
        let (internal_tx, internal_rx) = mpsc::unbounded_channel();
        Self {
            events,
            cmd_rx,
            internal_tx,
            internal_rx,
            data_dir,
            running: HashMap::new(),
            restart_queue: HashMap::new(),
            nostr_announcers: HashMap::new(),
            nostr_enabled: nostr_publish::enabled_from_env(),
            nostr_relays: nostr_publish::relays_from_env(),
            community_publish: HashMap::new(),
            online: std::collections::HashSet::new(),
            system: System::new().ok(),
        }
    }

    async fn run(&mut self) {
        crate::remote_directory::start(nostr_publish::relays_from_env());
        if self.nostr_enabled {
            let app_config = crate::config::AppConfig::load(&self.data_dir.join("config.toml"));
            for dir in &app_config.servers {
                if let Ok(config) = crate::config::load_server_config(dir) {
                    if config.community_publish {
                        self.community_publish
                            .insert(id_from_path(dir), (config.name.clone(), config.port));
                    }
                }
            }
        }
        let mut panel_announcer: Option<std::sync::Arc<nostr_publish::Announcer>> = None;
        if self.nostr_enabled {
            // Answers WebRTC offers from the Fabric list. It only reaches servers that are listed right now.
            let key_path = self.data_dir.join("community").join("panel.key");
            match nostr_publish::load_or_create_identity(&key_path) {
                Ok(identity) => {
                    let events = self.events.clone();
                    crate::webrtc_bridge::set_log_sink(std::sync::Arc::new(
                        move |server_id: &str, line: &str| {
                            events.emit(DaemonEvent::Log {
                                id: server_id.to_string(),
                                line: line.to_string(),
                            });
                        },
                    ));
                    crate::webrtc_bridge::start(
                        self.nostr_relays.clone(),
                        std::sync::Arc::new(identity),
                    )
                }
                Err(err) => tracing::warn!("community bridge disabled: {err:#}"),
            }
            // Panel presence: other panels should find this panel as soon as
            // the app is open, even with every Minecraft server stopped, so
            // they can add it as a host and start servers remotely.
            let key_path = self.data_dir.join("community").join("panel.key");
            match nostr_publish::load_or_create_identity(&key_path) {
                Ok(identity) => {
                    match nostr_publish::Announcer::new(
                        "panel-presence".to_string(),
                        self.nostr_relays.clone(),
                        identity,
                    ) {
                        Ok(announcer) => {
                            panel_announcer = Some(std::sync::Arc::new(announcer));
                        }
                        Err(err) => tracing::warn!("panel announcements disabled: {err:#}"),
                    }
                }
                Err(err) => tracing::warn!("panel announcements disabled: {err:#}"),
            }
        }
        let mut process_tick = tokio::time::interval(PROCESS_TICK);
        process_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut resource_tick = tokio::time::interval(RESOURCE_TICK);
        resource_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut panel_tick = tokio::time::interval(NOSTR_ANNOUNCE_INTERVAL);
        panel_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        // Panel announcements run in their own task (see panel_tick below):
        // awaiting relays/mining inline here would starve command handling.
        let panel_announcing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

        loop {
            tokio::select! {
                command = self.cmd_rx.recv() => {
                    match command {
                        Some(command) => {
                            if self.handle_command(command).await {
                                break;
                            }
                        }
                        None => break,
                    }
                }
                event = self.internal_rx.recv() => {
                    match event {
                        Some(InternalEvent::Log { id, line }) => self.handle_log(id, line),
                        Some(InternalEvent::JavaReady {
                            id,
                            dir,
                            mut config,
                            java_path,
                        }) => {
                            config.java_path = java_path.display().to_string();
                            if let Err(err) = save_server_config(&dir, &config) {
                                tracing::warn!("cannot save server.toml: {err:#}");
                            }
                            self.events.emit(DaemonEvent::JavaInstalled {
                                id: id.clone(),
                                config: config.clone(),
                            });
                            self.start_server(id, dir, config).await;
                        }
                        None => {}
                    }
                }
                _ = process_tick.tick() => {
                    self.check_processes().await;
                }
                _ = resource_tick.tick() => {
                    self.sample_resources();
                }
                _ = panel_tick.tick() => {
                    if let Some(announcer) = &panel_announcer {
                        let owner = crate::ui::login::current_name();
                        let name = if owner.trim().is_empty() {
                            "Panou AetherPanel".to_string()
                        } else {
                            format!("{} (panou)", owner.trim())
                        };
                        // Published servers by name, even while stopped, so
                        // they appear in other panels' lists like here.
                        let mut servers: Vec<(String, String)> = self
                            .community_publish
                            .iter()
                            .map(|(id, (server_name, _port))| {
                                let status = if self.online.contains(id) {
                                    "Online"
                                } else if self.running.contains_key(id) {
                                    "Starting"
                                } else {
                                    "Offline"
                                };
                                (
                                    server_name.chars().take(80).collect::<String>(),
                                    status.to_string(),
                                )
                            })
                            .collect();
                        servers.sort_by(|first, second| {
                            first.0.to_lowercase().cmp(&second.0.to_lowercase())
                        });
                        // Fire-and-forget: relay timeouts and PoW mining must
                        // never stall this loop (it also handles Start).
                        let busy = panel_announcing.swap(true, std::sync::atomic::Ordering::SeqCst);
                        if !busy {
                            let announcer = announcer.clone();
                            let guard = panel_announcing.clone();
                            tokio::spawn(async move {
                                if let Err(err) = announcer.announce_panel(&name, &servers).await {
                                    tracing::debug!("panel announcement failed: {err:#}");
                                }
                                guard.store(false, std::sync::atomic::Ordering::SeqCst);
                            });
                        }
                    }
                }
            }
        }
    }

    /// Returns `true` when the manager must shut down.
    async fn handle_command(&mut self, command: UiCommand) -> bool {
        match command {
            UiCommand::Start { id, dir, config } => {
                crate::remote_access::note_launch(&id, &dir, &config);
                self.start_server(id, dir, config).await;
            }
            UiCommand::Restart { id, dir, config } => {
                crate::remote_access::note_launch(&id, &dir, &config);
                if self.running.contains_key(&id) {
                    self.restart_queue.insert(id.clone(), (dir, config));
                    self.request_stop(&id).await;
                } else {
                    self.start_server(id, dir, config).await;
                }
            }
            UiCommand::Stop { id } => {
                self.restart_queue.remove(&id);
                self.request_stop(&id).await;
            }
            UiCommand::Kill { id } => {
                self.restart_queue.remove(&id);
                self.kill_server(&id);
            }
            UiCommand::SendCommand { id, line } => {
                self.send_line(&id, &line).await;
            }
            UiCommand::ListBackups { id, dir } => {
                let _ = dir;
                match backups::backups_dir(&self.data_dir, &id) {
                    Ok(store) => {
                        let events = self.events.clone();
                        tokio::spawn(async move {
                            match tokio::task::spawn_blocking(move || backups::list(&store)).await {
                                Ok(Ok(list)) => events.emit(DaemonEvent::BackupsListed { id, backups: list }),
                                Ok(Err(err)) => events.emit(DaemonEvent::BackupFailed { id, message: format!("{err:#}") }),
                                Err(err) => events.emit(DaemonEvent::BackupFailed { id, message: err.to_string() }),
                            }
                        });
                    }
                    Err(err) => self.events.emit(DaemonEvent::BackupFailed { id, message: format!("{err:#}") }),
                }
            }
            UiCommand::CreateBackup { id, dir } => {
                if self.running.contains_key(&id) {
                    self.events.emit(DaemonEvent::BackupFailed {
                        id,
                        message: "Stop the server before making a backup.".to_string(),
                    });
                } else {
                    match backups::backups_dir(&self.data_dir, &id) {
                        Ok(store) => {
                            let events = self.events.clone();
                            tokio::spawn(async move {
                                let server_dir = dir.clone();
                                let result = tokio::task::spawn_blocking(move || backups::create(&server_dir, &store)).await;
                                match result {
                                    Ok(Ok(name)) => events.emit(DaemonEvent::BackupDone { id, message: format!("Backup created: {name}") }),
                                    Ok(Err(err)) => events.emit(DaemonEvent::BackupFailed { id, message: format!("{err:#}") }),
                                    Err(err) => events.emit(DaemonEvent::BackupFailed { id, message: err.to_string() }),
                                }
                            });
                        }
                        Err(err) => self.events.emit(DaemonEvent::BackupFailed { id, message: format!("{err:#}") }),
                    }
                }
            }
            UiCommand::DeleteBackup { id, dir, name } => {
                let _ = dir;
                match backups::backups_dir(&self.data_dir, &id).and_then(|store| backups::delete(&store, &name).map(|_| name.clone())) {
                    Ok(name) => self.events.emit(DaemonEvent::BackupDone { id, message: format!("Backup deleted: {name}") }),
                    Err(err) => self.events.emit(DaemonEvent::BackupFailed { id, message: format!("{err:#}") }),
                }
            }
            UiCommand::RestoreBackup { id, dir, name } => {
                if self.running.contains_key(&id) {
                    self.events.emit(DaemonEvent::BackupFailed {
                        id,
                        message: "Stop the server before restoring a backup.".to_string(),
                    });
                } else {
                    match backups::backups_dir(&self.data_dir, &id) {
                        Ok(store) => {
                            let events = self.events.clone();
                            tokio::spawn(async move {
                                let server_dir = dir.clone();
                                let restore_name = name.clone();
                                let result = tokio::task::spawn_blocking(move || backups::restore(&server_dir, &store, &restore_name)).await;
                                match result {
                                    Ok(Ok(())) => events.emit(DaemonEvent::BackupDone { id, message: format!("Backup restored: {name}") }),
                                    Ok(Err(err)) => events.emit(DaemonEvent::BackupFailed { id, message: format!("{err:#}") }),
                                    Err(err) => events.emit(DaemonEvent::BackupFailed { id, message: err.to_string() }),
                                }
                            });
                        }
                        Err(err) => self.events.emit(DaemonEvent::BackupFailed { id, message: format!("{err:#}") }),
                    }
                }
            }
            UiCommand::SaveStartup { id, dir, config } => {
                match save_server_config(&dir, &config) {
                    Ok(()) => self.events.emit(DaemonEvent::Log {
                        id,
                        line: "[Aether] Startup settings saved. They apply on the next start.".to_string(),
                    }),
                    Err(err) => self.events.emit(DaemonEvent::Log {
                        id,
                        line: format!("[Aether] ERROR cannot save startup settings: {err:#}"),
                    }),
                }
            }
            UiCommand::RenameServer { id, dir, name } => {
                self.rename_server(id, dir, name);
            }
            UiCommand::DeleteServer {
                id,
                dir,
                delete_backups,
            } => {
                self.delete_server(id, dir, delete_backups);
            }
            UiCommand::SetCommunityPublish { id, dir, enabled } => {
                self.set_community_publish(id, dir, enabled);
            }
            UiCommand::CreateServer {
                request_id,
                request,
            } => {
                self.spawn_create(request_id, request);
            }
            UiCommand::InstallJavaAndStart { id, dir, config } => {
                self.spawn_java_install(id, dir, config);
            }
            UiCommand::ListFiles { id, dir, rel } => {
                let events = self.events.clone();
                let rel_for_task = rel.clone();
                tokio::spawn(async move {
                    match files::list_dir(&dir, &rel_for_task).await {
                        Ok(entries) => events.emit(DaemonEvent::FilesListed {
                            id,
                            rel: rel_for_task,
                            entries,
                        }),
                        Err(err) => events.emit(DaemonEvent::FileError {
                            id,
                            message: format!("{err:#}"),
                        }),
                    }
                });
            }
            UiCommand::DeletePath { id, dir, rel } => {
                let events = self.events.clone();
                tokio::spawn(async move {
                    match files::delete_path(&dir, &rel).await {
                        Ok(()) => events.emit(DaemonEvent::FileDeleted { id }),
                        Err(err) => events.emit(DaemonEvent::FileError {
                            id,
                            message: format!("{err:#}"),
                        }),
                    }
                });
            }
            UiCommand::CreateFolder { id, dir, rel, name } => {
                let events = self.events.clone();
                tokio::spawn(async move {
                    match files::create_folder(&dir, &rel, &name).await {
                        Ok(()) => events.emit(DaemonEvent::FileChanged { id }),
                        Err(err) => events.emit(DaemonEvent::FileError {
                            id,
                            message: format!("{err:#}"),
                        }),
                    }
                });
            }
            UiCommand::RenamePath {
                id,
                dir,
                rel,
                new_name,
            } => {
                let events = self.events.clone();
                tokio::spawn(async move {
                    match files::rename_path(&dir, &rel, &new_name).await {
                        Ok(()) => events.emit(DaemonEvent::FileChanged { id }),
                        Err(err) => events.emit(DaemonEvent::FileError {
                            id,
                            message: format!("{err:#}"),
                        }),
                    }
                });
            }
            UiCommand::MovePaths {
                id,
                dir,
                rels,
                dest,
            } => {
                let events = self.events.clone();
                tokio::spawn(async move {
                    match files::move_paths(&dir, &rels, &dest).await {
                        Ok(_) => events.emit(DaemonEvent::FileChanged { id }),
                        Err(err) => events.emit(DaemonEvent::FileError {
                            id,
                            message: format!("{err:#}"),
                        }),
                    }
                });
            }
            UiCommand::ArchivePaths {
                id,
                dir,
                rels,
                parent,
                name,
            } => {
                let events = self.events.clone();
                tokio::spawn(async move {
                    match files::archive_paths(&dir, &rels, &parent, &name).await {
                        Ok(_) => events.emit(DaemonEvent::FileChanged { id: id.clone() }),
                        Err(err) => events.emit(DaemonEvent::FileError {
                            id,
                            message: format!("{err:#}"),
                        }),
                    }
                });
            }
            UiCommand::CopyIntoFolder {
                id,
                dir,
                rel,
                sources,
            } => {
                let events = self.events.clone();
                tokio::spawn(async move {
                    match files::copy_into_folder(&dir, &rel, &sources).await {
                        Ok(_) => events.emit(DaemonEvent::FileChanged { id }),
                        Err(err) => events.emit(DaemonEvent::FileError {
                            id,
                            message: format!("{err:#}"),
                        }),
                    }
                });
            }
            UiCommand::ReadFile { id, dir, rel } => {
                let events = self.events.clone();
                let rel_for_task = rel.clone();
                tokio::spawn(async move {
                    match files::read_text_file(&dir, &rel_for_task).await {
                        Ok(content) => events.emit(DaemonEvent::FileContent {
                            id,
                            rel: rel_for_task,
                            content,
                        }),
                        Err(err) => events.emit(DaemonEvent::FileError {
                            id,
                            message: format!("{err:#}"),
                        }),
                    }
                });
            }
            UiCommand::WriteFile {
                id,
                dir,
                rel,
                content,
            } => {
                let events = self.events.clone();
                let rel_for_task = rel.clone();
                tokio::spawn(async move {
                    match files::write_text_file(&dir, &rel_for_task, &content).await {
                        Ok(()) => events.emit(DaemonEvent::FileSaved {
                            id,
                            rel: rel_for_task,
                        }),
                        Err(err) => events.emit(DaemonEvent::FileError {
                            id,
                            message: format!("{err:#}"),
                        }),
                    }
                });
            }
            UiCommand::CheckUpdate => {
                let events = self.events.clone();
                tokio::spawn(async move {
                    let Ok(client) = paper::http_client() else {
                        return;
                    };
                    match update::check_latest(&client).await {
                        Ok(Some(info)) => {
                            tracing::info!("update available: v{}", info.version);
                            events.emit(DaemonEvent::UpdateAvailable { info });
                        }
                        Ok(None) => {}
                        Err(err) => tracing::warn!("update check failed: {err:#}"),
                    }
                });
            }
            UiCommand::InstallUpdate { url, version } => {
                // Stop every running server before the executable is replaced.
                self.shutdown_all().await;
                self.spawn_update(url, version);
            }
            UiCommand::ShutdownAll => {
                self.shutdown_all().await;
                return true;
            }
        }
        false
    }

    fn rename_server(&mut self, id: ServerId, dir: PathBuf, name: String) {
        let name = name.trim().to_string();
        if name.is_empty() {
            self.events.emit(DaemonEvent::Log {
                id,
                line: "[Aether] ERROR the server name cannot be empty.".to_string(),
            });
            return;
        }
        let result = crate::config::load_server_config(&dir)
            .and_then(|mut config| {
                config.name = name.clone();
                save_server_config(&dir, &config)
            });
        let line = match result {
            Ok(()) => format!(
                "[Aether] Server renamed to {name}. Backups, permissions and the server folder are unchanged."
            ),
            Err(err) => format!("[Aether] ERROR cannot rename the server: {err:#}"),
        };
        self.events.emit(DaemonEvent::Log { id, line });
    }

    fn delete_server(&mut self, id: ServerId, dir: PathBuf, delete_backups: bool) {
        if self.running.contains_key(&id) || self.online.contains(&id) {
            self.events.emit(DaemonEvent::Log {
                id,
                line: "[Aether] ERROR stop the server before deleting it.".to_string(),
            });
            return;
        }
        if let Err(err) = std::fs::remove_dir_all(&dir) {
            self.events.emit(DaemonEvent::Log {
                id,
                line: format!("[Aether] ERROR cannot delete the server folder: {err}"),
            });
            return;
        }
        if delete_backups {
            let store = backups::backups_dir(&self.data_dir, &id);
            match store {
                Ok(store) if store.exists() => {
                    if let Err(err) = std::fs::remove_dir_all(&store) {
                        self.events.emit(DaemonEvent::Log {
                            id,
                            line: format!("[Aether] ERROR cannot delete the backups: {err}"),
                        });
                        return;
                    }
                }
                Ok(_) => {}
                Err(err) => {
                    self.events.emit(DaemonEvent::Log {
                        id,
                        line: format!("[Aether] ERROR cannot find the backups: {err:#}"),
                    });
                    return;
                }
            }
        }
        self.events.emit(DaemonEvent::ServerDeleted { id });
    }

    fn set_community_publish(&mut self, id: ServerId, dir: PathBuf, enabled: bool) {
        match crate::config::load_server_config(&dir) {
            Ok(mut config) => {
                config.community_publish = enabled;
                if let Err(err) = save_server_config(&dir, &config) {
                    tracing::warn!("cannot save server.toml: {err:#}");
                }
            }
            Err(err) => tracing::warn!("cannot read server.toml: {err:#}"),
        }
        if enabled {
            let target = (config_name_or(&dir), config_port_or(&dir));
            self.community_publish.insert(id.clone(), target.clone());
            if self.online.contains(&id) {
                self.start_nostr_announcements(&id, target.0, target.1);
            }
        } else {
            self.community_publish.remove(&id);
            self.stop_nostr_announcements(&id);
        }
        self.events.emit(DaemonEvent::Log {
            id,
            line: format!("[Community] Public listing {}.", if enabled { "on" } else { "off" }),
        });
    }

    fn start_nostr_announcements(&mut self, id: &ServerId, name: String, port: u16) {
        if !self.nostr_enabled {
            return;
        }
        self.stop_nostr_announcements(id);
        let key_path = self.data_dir.join("community").join("panel.key");
        let identity = match nostr_publish::load_or_create_identity(&key_path) {
            Ok(identity) => identity,
            Err(err) => {
                self.events.emit(DaemonEvent::Log {
                    id: id.clone(),
                    line: format!("[Community] ERROR panel key unavailable: {err:#}"),
                });
                return;
            }
        };
        let announcer = match nostr_publish::Announcer::new(
            nostr_publish::listing_id(id),
            self.nostr_relays.clone(),
            identity,
        ) {
            Ok(announcer) => std::sync::Arc::new(announcer),
            Err(err) => {
                self.events.emit(DaemonEvent::Log {
                    id: id.clone(),
                    line: format!("[Community] ERROR Nostr announcements are disabled: {err:#}"),
                });
                return;
            }
        };
        // Offers are accepted only while this server is listed (set here, cleared in stop_nostr_announcements).
        crate::webrtc_bridge::set_target(&nostr_publish::listing_id(id), id, port);
        let task_announcer = announcer.clone();
        let events = self.events.clone();
        let log_id = id.clone();
        let relay_total = task_announcer.relay_count();
        let handle = tokio::spawn(async move {
            // Log state changes only, so a relay outage does not flood the console.
            // Outer None: never announced. Some(None): failing. Some(Some(n)): n relays accepted.
            let mut known: Option<Option<usize>> = None;
            loop {
                match task_announcer.announce(&name, port).await {
                    Ok((accepted, summary)) => {
                        if known != Some(Some(accepted)) {
                            known = Some(Some(accepted));
                            events.emit(DaemonEvent::Log {
                                id: log_id.clone(),
                                line: format!("[Community] Server announced on {accepted}/{relay_total} public Nostr relays ({summary})."),
                            });
                        }
                    }
                    Err(err) => {
                        if known != Some(None) {
                            known = Some(None);
                            events.emit(DaemonEvent::Log {
                                id: log_id.clone(),
                                line: format!("[Community] ERROR Nostr announcement failed: {err:#}"),
                            });
                        }
                    }
                }
                tokio::time::sleep(NOSTR_ANNOUNCE_INTERVAL).await;
            }
        });
        self.nostr_announcers.insert(id.clone(), (announcer, handle));
    }

    fn stop_nostr_announcements(&mut self, id: &ServerId) {
        crate::webrtc_bridge::remove_target(&nostr_publish::listing_id(id));
        if let Some((announcer, handle)) = self.nostr_announcers.remove(id) {
            handle.abort();
            // The withdrawal is independent of the aborted announcement loop.
            tokio::spawn(async move {
                let _ = announcer.withdraw().await;
            });
        }
    }

    fn spawn_java_install(&self, id: ServerId, dir: PathBuf, config: ServerConfig) {
        let events = self.events.clone();
        let internal_tx = self.internal_tx.clone();
        let data_dir = self.data_dir.clone();
        tokio::spawn(async move {
            let sink = events.clone();
            let progress_id = id.clone();
            let progress = move |fraction: Option<f32>, text: String| {
                sink.emit(DaemonEvent::JavaProgress {
                    id: progress_id.clone(),
                    fraction,
                    text,
                });
            };

            match java::install_portable_jre(&data_dir, &progress).await {
                Ok(java_path) => {
                    let _ = internal_tx.send(InternalEvent::JavaReady {
                        id,
                        dir,
                        config,
                        java_path,
                    });
                }
                Err(err) => {
                    events.emit(DaemonEvent::JavaInstallFailed {
                        id,
                        message: format!("{err:#}"),
                    });
                }
            }
        });
    }

    fn spawn_update(&self, url: String, version: String) {
        let events = self.events.clone();
        let data_dir = self.data_dir.clone();
        tokio::spawn(async move {
            let sink = events.clone();
            let progress = move |fraction: Option<f32>, text: String| {
                sink.emit(DaemonEvent::UpdateProgress { fraction, text });
            };
            match update::download_and_apply(&url, &version, &data_dir, &progress).await {
                Ok(()) => events.emit(DaemonEvent::UpdateReady { version }),
                Err(err) => events.emit(DaemonEvent::UpdateFailed {
                    message: format!("{err:#}"),
                }),
            }
        });
    }

    async fn start_server(&mut self, id: ServerId, dir: PathBuf, config: ServerConfig) {
        if self.running.contains_key(&id) {
            return;
        }
        if config.community_publish {
            self.community_publish
                .insert(id.clone(), (config.name.clone(), config.port));
        } else {
            self.community_publish.remove(&id);
        }

        let jar_path = dir.join(&config.jar_file);
        if !jar_path.is_file() {
            let message = format!(
                "Cannot start '{}': {} was not found in {}. Add a server jar or create a Paper server.",
                config.name,
                config.jar_file,
                dir.display()
            );
            self.events.emit(DaemonEvent::Error {
                id: id.clone(),
                message,
            });
            self.events.emit(DaemonEvent::Status {
                id,
                status: ServerStatus::Offline,
            });
            return;
        }

        let Some(java_exe) = java::resolve_java(&config.java_path, &self.data_dir) else {
            // No Java anywhere: let the UI offer the portable one-click install.
            self.events.emit(DaemonEvent::Status {
                id: id.clone(),
                status: ServerStatus::Offline,
            });
            self.events.emit(DaemonEvent::JavaMissing { id });
            return;
        };

        let mut command = Command::new(&java_exe);
        command.current_dir(&dir);
        command.arg(format!("-Xms{}M", config.ram_mb));
        command.arg(format!("-Xmx{}M", config.ram_mb));
        if config.aikar_flags {
            for flag in AIKAR_FLAGS {
                command.arg(flag);
            }
        } else {
            for flag in ZGC_FLAGS {
                command.arg(flag);
            }
        }
        for arg in &config.extra_args {
            command.arg(arg);
        }
        command.arg("-jar").arg(&config.jar_file).arg("nogui");
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // The app is a GUI process on Windows; do not open a console window
        // for the Java child process.
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }

        match command.spawn() {
            Ok(mut child) => {
                let pid = child.id().unwrap_or(0);
                let stdin = child.stdin.take();

                if let Some(stdout) = child.stdout.take() {
                    self.spawn_log_reader(id.clone(), stdout);
                }
                if let Some(stderr) = child.stderr.take() {
                    self.spawn_log_reader(id.clone(), stderr);
                }

                self.running.insert(
                    id.clone(),
                    Running {
                        child,
                        stdin,
                        pid,
                        stopping: false,
                        stopping_since: None,
                        kill_sent: false,
                        java_outdated: false,
                    },
                );

                self.events.emit(DaemonEvent::Log {
                    id: id.clone(),
                    line: format!(
                        "[Aether] Starting '{}' with {} MB RAM using '{}' (pid {})",
                        config.name,
                        config.ram_mb,
                        java_exe.display(),
                        pid
                    ),
                });
                self.events.emit(DaemonEvent::Status {
                    id,
                    status: ServerStatus::Starting,
                });
            }
            Err(err) => {
                let message = format!(
                    "Cannot start '{}' with '{}': {}. Check the Java path in server.toml.",
                    config.name,
                    java_exe.display(),
                    err
                );
                self.events.emit(DaemonEvent::Error {
                    id: id.clone(),
                    message,
                });
                self.events.emit(DaemonEvent::Status {
                    id,
                    status: ServerStatus::Offline,
                });
            }
        }
    }

    fn spawn_log_reader<R>(&self, id: ServerId, reader: R)
    where
        R: tokio::io::AsyncRead + Unpin + Send + 'static,
    {
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(reader).lines();
            loop {
                match lines.next_line().await {
                    Ok(Some(line)) => {
                        let line = clean_line(&line);
                        if tx.send(InternalEvent::Log { id: id.clone(), line }).is_err() {
                            break;
                        }
                    }
                    Ok(None) | Err(_) => break,
                }
            }
        });
    }

    fn handle_log(&mut self, id: ServerId, line: String) {
        let became_online = match self.running.get(&id) {
            Some(running) => !running.stopping && line.contains("Done ("),
            None => false,
        };

        if became_online {
            self.online.insert(id.clone());
            self.events.emit(DaemonEvent::Status {
                id: id.clone(),
                status: ServerStatus::Online,
            });
            if let Some((name, port)) = self.community_publish.get(&id).cloned() {
                self.start_nostr_announcements(&id, name, port);
            }
        }

        // Paper prints this when the configured Java is too old for the
        // Minecraft version (e.g. a saved java-21 runtime or the system java).
        let needs_newer_java = line
            .to_ascii_lowercase()
            .contains("requires running the server with java")
            && match self.running.get_mut(&id) {
                Some(running) if !running.java_outdated => {
                    running.java_outdated = true;
                    true
                }
                _ => false,
            };

        self.events.emit(DaemonEvent::Log { id: id.clone(), line });
        if needs_newer_java {
            self.events.emit(DaemonEvent::JavaTooOld { id });
        }
    }

    /// Ask the server to stop by writing `stop` into its stdin.
    async fn request_stop(&mut self, id: &ServerId) {
        let Some(running) = self.running.get_mut(id) else {
            return;
        };
        if running.stopping {
            return;
        }
        running.stopping = true;
        running.stopping_since = Some(Instant::now());

        let sent = match running.stdin.as_mut() {
            Some(stdin) => {
                stdin.write_all(b"stop\n").await.is_ok() && stdin.flush().await.is_ok()
            }
            None => false,
        };

        if sent {
            self.events.emit(DaemonEvent::Log {
                id: id.clone(),
                line: "[Aether] Stop requested. Waiting for the server to save and exit..."
                    .to_string(),
            });
            self.events.emit(DaemonEvent::Status {
                id: id.clone(),
                status: ServerStatus::Stopping,
            });
        } else {
            let _ = running.child.start_kill();
        }
    }

    fn kill_server(&mut self, id: &ServerId) {
        let Some(running) = self.running.get_mut(id) else {
            return;
        };
        let _ = running.child.start_kill();
        self.events.emit(DaemonEvent::Log {
            id: id.clone(),
            line: "[Aether] Kill signal sent.".to_string(),
        });
    }

    async fn send_line(&mut self, id: &ServerId, line: &str) {
        let payload = format!("{}\n", line.trim_end_matches(['\r', '\n']));
        if payload.trim().is_empty() {
            return;
        }

        let Some(running) = self.running.get_mut(id) else {
            self.events.emit(DaemonEvent::Error {
                id: id.clone(),
                message: "The server is not running.".to_string(),
            });
            return;
        };

        let sent = match running.stdin.as_mut() {
            Some(stdin) => {
                stdin.write_all(payload.as_bytes()).await.is_ok()
                    && stdin.flush().await.is_ok()
            }
            None => false,
        };

        if !sent {
            self.events.emit(DaemonEvent::Error {
                id: id.clone(),
                message: "Cannot write to the console: stdin is closed (the server may be stopping).".to_string(),
            });
        }
    }

    async fn check_processes(&mut self) {
        let ids: Vec<ServerId> = self.running.keys().cloned().collect();

        for id in ids {
            let mut exited = None;
            let mut timed_out = false;

            if let Some(running) = self.running.get_mut(&id) {
                match running.child.try_wait() {
                    Ok(Some(status)) => exited = Some(status),
                    Ok(None) => {
                        if running.stopping
                            && !running.kill_sent
                            && running
                                .stopping_since
                                .is_some_and(|since| since.elapsed() >= STOP_TIMEOUT)
                        {
                            running.kill_sent = true;
                            timed_out = true;
                        }
                    }
                    Err(_) => {}
                }
            }

            if timed_out {
                if let Some(running) = self.running.get_mut(&id) {
                    let _ = running.child.start_kill();
                }
                self.events.emit(DaemonEvent::Log {
                    id: id.clone(),
                    line: format!(
                        "[Aether] Server did not stop within {} seconds. Killing the process.",
                        STOP_TIMEOUT.as_secs()
                    ),
                });
            }

            if let Some(status) = exited {
                self.handle_exit(id, status).await;
            }
        }
    }

    async fn handle_exit(&mut self, id: ServerId, status: std::process::ExitStatus) {
        self.online.remove(&id);
        self.stop_nostr_announcements(&id);
        self.running.remove(&id);
        let code = status
            .code()
            .map(|code| code.to_string())
            .unwrap_or_else(|| "terminated by signal".to_string());
        self.events.emit(DaemonEvent::Log {
            id: id.clone(),
            line: format!("[Aether] Process exited (code {code})."),
        });

        if let Some((dir, config)) = self.restart_queue.remove(&id) {
            self.events.emit(DaemonEvent::Log {
                id: id.clone(),
                line: "[Aether] Restarting...".to_string(),
            });
            self.events.emit(DaemonEvent::Status {
                id: id.clone(),
                status: ServerStatus::Offline,
            });
            self.start_server(id, dir, config).await;
        } else {
            self.events.emit(DaemonEvent::Resources {
                id: id.clone(),
                cpu_percent: 0.0,
                ram_bytes: 0,
            });
            self.events.emit(DaemonEvent::Status {
                id,
                status: ServerStatus::Offline,
            });
        }
    }

    fn sample_resources(&mut self) {
        if self.running.is_empty() {
            return;
        }

        let pids: Vec<Pid> = self
            .running
            .values()
            .filter(|running| running.pid != 0)
            .map(|running| Pid::from_u32(running.pid))
            .collect();
        if pids.is_empty() {
            return;
        }

        if self.system.is_none() {
            self.system = System::new().ok();
        }
        let Some(system) = self.system.as_mut() else {
            return;
        };

        system.refresh_processes(ProcessesToUpdate::Some(&pids), true);

        let samples: Vec<(ServerId, f32, u64)> = self
            .running
            .iter()
            .map(|(id, running)| {
                let pid = Pid::from_u32(running.pid);
                match system.process(pid) {
                    Some(process) => (id.clone(), process.cpu_usage(), process.memory()),
                    None => (id.clone(), 0.0, 0),
                }
            })
            .collect();

        for (id, cpu_percent, ram_bytes) in samples {
            self.events.emit(DaemonEvent::Resources {
                id,
                cpu_percent,
                ram_bytes,
            });
        }
    }

    fn spawn_create(&self, request_id: u64, request: CreateRequest) {
        let events = self.events.clone();
        tokio::spawn(async move {
            match create_server(request_id, &request, &events).await {
                Ok((dir, config, warning)) => {
                    events.emit(DaemonEvent::ServerCreated {
                        request_id,
                        dir,
                        config,
                        warning,
                    });
                }
                Err(err) => {
                    events.emit(DaemonEvent::CreateFailed {
                        request_id,
                        error: format!("{err:#}"),
                    });
                }
            }
        });
    }

    async fn shutdown_all(&mut self) {
        for (_, (announcer, handle)) in self.nostr_announcers.drain() {
            handle.abort();
            let _ = announcer.withdraw().await;
        }
        for running in self.running.values_mut() {
            let _ = running.child.start_kill();
        }
        for running in self.running.values_mut() {
            let _ = running.child.wait().await;
        }
        self.running.clear();
    }
}

/// Create the server folder, base files, optional Paper download and
/// `server.toml`. A failed Paper download is not fatal: the basic structure
/// stays and the warning is returned to the UI.
async fn create_server(
    request_id: u64,
    request: &CreateRequest,
    events: &EventSink,
) -> Result<(PathBuf, ServerConfig, Option<String>)> {
    let name = request.name.trim();
    if name.is_empty() {
        bail!("Server name cannot be empty.");
    }

    let slug = slugify(name);
    let dir = request.base_dir.join(&slug);

    if dir.join("server.toml").exists() {
        bail!(
            "A server already exists in {}. Choose another name or folder.",
            dir.display()
        );
    }

    let progress = |message: String| {
        events.emit(DaemonEvent::CreateProgress {
            request_id,
            message,
        });
    };

    progress("Creating folder structure...".to_string());
    tokio::fs::create_dir_all(&dir)
        .await
        .with_context(|| format!("cannot create folder {}", dir.display()))?;

    let mut config = ServerConfig {
        name: name.to_string(),
        ram_mb: request.ram_mb.clamp(256, 1_048_576),
        java_path: request.java_path.clone(),
        jar_file: "server.jar".to_string(),
        port: request.port,
        aikar_flags: request.aikar_flags,
        extra_args: Vec::new(),
        server_type: request.server_type,
        mc_version: None,
        paper_build: None,
        community_publish: false,
    };

    write_base_files(&dir, &config)?;

    let mut warning = None;

    if request.server_type == ServerType::Paper {
        progress("Looking up the latest PaperMC build...".to_string());
        let client = paper::http_client();

        match client {
            Ok(client) => match paper::fetch_build_for_version(&client, paper::TARGET_VERSION).await {
                Ok(build) => {
                    config.mc_version = Some(build.version.clone());
                    config.paper_build = Some(build.build);
                    progress(format!(
                        "Downloading Paper {} build {} ({}) - 0%",
                        build.version, build.build, build.channel
                    ));

                    let dest = dir.join(&config.jar_file);
                    let mut last_percent = u64::MAX;
                    let download = paper::download_build(
                        &client,
                        &build,
                        &dest,
                        |downloaded, total| {
                            let percent = if total > 0 {
                                (downloaded.saturating_mul(100) / total).min(100)
                            } else {
                                0
                            };
                            if percent != last_percent {
                                last_percent = percent;
                                progress(format!(
                                    "Downloading Paper {} build {} - {}% ({:.1} / {:.1} MB)",
                                    build.version,
                                    build.build,
                                    percent,
                                    downloaded as f64 / 1_048_576.0,
                                    total as f64 / 1_048_576.0
                                ));
                            }
                        },
                    )
                    .await;

                    match download {
                        Ok(()) => {
                            progress(format!("Paper downloaded ({}).", build.file_name));
                        }
                        Err(err) => {
                            let text = format!(
                                "Paper download failed: {err:#}. The folder was created without server.jar."
                            );
                            progress(text.clone());
                            warning = Some(text);
                        }
                    }
                }
                Err(err) => {
                    let text = format!(
                        "Could not find the latest PaperMC build: {err:#}. The folder was created without server.jar."
                    );
                    progress(text.clone());
                    warning = Some(text);
                }
            },
            Err(err) => {
                let text = format!(
                    "HTTP client error: {err:#}. The folder was created without server.jar."
                );
                progress(text.clone());
                warning = Some(text);
            }
        }
    }

    progress("Writing server.toml...".to_string());
    save_server_config(&dir, &config)?;

    Ok((dir, config, warning))
}

/// Remove ANSI escape sequences and carriage returns from a log line.
pub fn clean_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            continue;
        }
        if ch != '\r' {
            out.push(ch);
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_line_strips_ansi_colors() {
        let raw = "\u{1b}[32m[12:00:00 INFO]: Done (2.345s)!\u{1b}[m\r";
        assert_eq!(clean_line(raw), "[12:00:00 INFO]: Done (2.345s)!");
        assert_eq!(clean_line("plain line"), "plain line");
    }
}
