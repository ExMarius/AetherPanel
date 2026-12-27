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
    config::{AIKAR_FLAGS, ZGC_FLAGS, save_server_config, slugify, write_base_files},
    community, discovery, direct, files, java, registry,
    models::*,
    paper, update,
};

/// Milliseconds between two process exit checks.
const PROCESS_TICK: Duration = Duration::from_millis(250);
/// Seconds between two CPU/RAM samples.
const RESOURCE_TICK: Duration = Duration::from_secs(1);
/// Time a server gets to stop gracefully after the `stop` command.
const STOP_TIMEOUT: Duration = Duration::from_secs(20);
/// Tailcat should print its invitation immediately after startup.
const COMMUNITY_START_TIMEOUT: Duration = Duration::from_secs(15);

/// Start the manager task. Must be called inside a tokio runtime.
pub fn spawn(events: EventSink, data_dir: PathBuf) -> mpsc::UnboundedSender<UiCommand> {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut manager = Manager::new(events, cmd_rx, data_dir);
        manager.run().await;
    });
    cmd_tx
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
    CommunityAddress {
        id: ServerId,
        address: String,
    },
    CommunityLog {
        id: ServerId,
        line: String,
    },
    DirectReady {
        id: ServerId,
        token: u64,
        session: direct::Session,
    },
    DirectFailed {
        id: ServerId,
        token: u64,
        message: String,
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
    community: HashMap<ServerId, community::Session>,
    community_hosts: HashMap<ServerId, (String, u16)>,
    community_entries: HashMap<ServerId, registry::RegistryEntry>,
    direct: HashMap<ServerId, direct::Session>,
    direct_starting: HashMap<ServerId, u64>,
    next_direct_token: u64,
    discovery: discovery::Discovery,
    registry: Option<registry::RegistryClient>,
    system: Option<System>,
}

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
            community: HashMap::new(),
            community_hosts: HashMap::new(),
            community_entries: HashMap::new(),
            direct: HashMap::new(),
            direct_starting: HashMap::new(),
            next_direct_token: 1,
            discovery: discovery::Discovery::spawn(),
            registry: registry::RegistryClient::from_env(),
            system: System::new().ok(),
        }
    }

    async fn run(&mut self) {
        let mut process_tick = tokio::time::interval(PROCESS_TICK);
        process_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut resource_tick = tokio::time::interval(RESOURCE_TICK);
        resource_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut direct_tick = tokio::time::interval(Duration::from_secs(60));
        direct_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);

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
                        Some(InternalEvent::CommunityAddress { id, address }) => {
                            if let Some(session) = self.community.get_mut(&id) {
                                session.address = Some(address.clone());
                                self.events.emit(DaemonEvent::CommunityInvite {
                                    id: id.clone(),
                                    address: address.clone(),
                                });
                                if let Some((name, port)) = self.community_hosts.get(&id).cloned() {
                                    let entry = registry::entry(&id, name, address, port);
                                    self.community_entries.insert(id.clone(), entry.clone());
                                    self.discovery.put(entry.clone());
                                    if let Some(registry_client) = self.registry.clone() {
                                        let events = self.events.clone();
                                        tokio::spawn(async move {
                                            match registry_client.register(&entry).await {
                                                Ok(()) => events.emit(DaemonEvent::Log {
                                                    id: id.clone(),
                                                    line: "[Community] Server published to the registry."
                                                        .to_string(),
                                                }),
                                                Err(err) => events.emit(DaemonEvent::Log {
                                                    id,
                                                    line: format!(
                                                        "[Community] ERROR registry publication failed: {err:#}"
                                                    ),
                                                }),
                                            }
                                        });
                                    }
                                }
                            }
                        }
                        Some(InternalEvent::CommunityLog { id, line }) => {
                            self.events.emit(DaemonEvent::Log {
                                id,
                                line: format!("[Tailcat] {line}"),
                            });
                        }
                        Some(InternalEvent::DirectReady { id, token, session }) => {
                            if self.direct_starting.get(&id) != Some(&token) {
                                // The user stopped or replaced this request while
                                // UPnP discovery was in flight.
                                tokio::spawn(async move {
                                    let _ = session.stop().await;
                                });
                            } else {
                                self.direct_starting.remove(&id);
                                if self.running.contains_key(&id) {
                                    let address = session.address();
                                    self.direct.insert(id.clone(), session);
                                    self.events.emit(DaemonEvent::DirectAddress {
                                        id,
                                        address,
                                    });
                                } else {
                                    tokio::spawn(async move {
                                        let _ = session.stop().await;
                                    });
                                    self.events.emit(DaemonEvent::DirectStopped { id });
                                }
                            }
                        }
                        Some(InternalEvent::DirectFailed { id, token, message }) => {
                            if self.direct_starting.get(&id) == Some(&token) {
                                self.direct_starting.remove(&id);
                                self.events.emit(DaemonEvent::DirectError { id, message });
                            }
                        }
                        None => {}
                    }
                }
                _ = direct_tick.tick() => {
                    self.renew_direct_mappings();
                }
                _ = process_tick.tick() => {
                    self.check_processes().await;
                }
                _ = resource_tick.tick() => {
                    self.sample_resources();
                }
            }
        }
    }

    /// Returns `true` when the manager must shut down.
    async fn handle_command(&mut self, command: UiCommand) -> bool {
        match command {
            UiCommand::Start { id, dir, config } => {
                self.start_server(id, dir, config).await;
            }
            UiCommand::Restart { id, dir, config } => {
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
                self.kill_server(&id).await;
            }
            UiCommand::SendCommand { id, line } => {
                self.send_line(&id, &line).await;
            }
            UiCommand::CreateCommunityInvite { id, name, port } => {
                self.create_community_invite(id, name, port).await;
            }
            UiCommand::StopCommunityInvite { id } => {
                self.stop_community_invite(&id);
            }
            UiCommand::StartDirect { id, port } => {
                self.start_direct(id, port).await;
            }
            UiCommand::StopDirect { id } => {
                self.stop_direct(&id).await;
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

    async fn create_community_invite(&mut self, id: ServerId, name: String, port: u16) {
        if self.community.contains_key(&id) {
            self.events.emit(DaemonEvent::CommunityInviteError {
                id,
                message: "A Tailcat session is already active for this server."
                    .to_string(),
            });
            return;
        }
        self.community_hosts.insert(id.clone(), (name, port));
        match community::start(port).await {
            Ok((session, mut lines)) => {
                self.community.insert(id.clone(), session);
                let tx = self.internal_tx.clone();
                let event_id = id.clone();
                tokio::spawn(async move {
                    while let Some(line) = lines.recv().await {
                        if let Some(address) = community::extract_address(&line) {
                            if tx
                                .send(InternalEvent::CommunityAddress {
                                    id: event_id.clone(),
                                    address,
                                })
                                .is_err()
                            {
                                break;
                            }
                        } else if tx
                            .send(InternalEvent::CommunityLog {
                                id: event_id.clone(),
                                line,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                });
            }
            Err(err) => {
                self.community_hosts.remove(&id);
                self.events.emit(DaemonEvent::CommunityInviteError {
                    id,
                    message: format!("{err:#}"),
                });
            }
        }
    }

    fn unregister_community(&self, id: &ServerId) {
        if let Some(registry_client) = self.registry.clone() {
            let registry_id = registry::registry_id(id);
            tokio::spawn(async move {
                if let Err(err) = registry_client.unregister(&registry_id).await {
                    tracing::warn!("cannot unregister community server: {err:#}");
                }
            });
        }
    }

    fn remove_community_entry(&mut self, id: &ServerId) {
        if let Some(entry) = self.community_entries.remove(id) {
            self.discovery.remove(&entry);
        }
        self.unregister_community(id);
    }

    fn stop_community_session(&mut self, id: &ServerId) {
        self.remove_community_entry(id);
        self.community_hosts.remove(id);
        if let Some(mut session) = self.community.remove(id) {
            let _ = session.child.start_kill();
        }
    }

    fn stop_community_invite(&mut self, id: &ServerId) {
        let had_session = self.community.contains_key(id);
        if had_session {
            self.stop_community_session(id);
        } else {
            self.remove_community_entry(id);
            self.community_hosts.remove(id);
        }
        if had_session {
            self.events
                .emit(DaemonEvent::CommunityInviteStopped { id: id.clone() });
        }
    }

    async fn start_direct(&mut self, id: ServerId, port: u16) {
        if !self.running.contains_key(&id) {
            self.events.emit(DaemonEvent::DirectError {
                id,
                message: "Start the Minecraft server before enabling direct access.".to_string(),
            });
            return;
        }
        if self.direct.contains_key(&id) || self.direct_starting.contains_key(&id) {
            self.events.emit(DaemonEvent::DirectError {
                id,
                message: "Direct access is already active for this server.".to_string(),
            });
            return;
        }

        // Direct mode is an alternative to the tunnel, not an additional
        // exposure of the same server. The existing community flow can resume
        // when the direct mapping is stopped.
        self.stop_community_invite(&id);
        self.next_direct_token += 1;
        let token = self.next_direct_token;
        self.direct_starting.insert(id.clone(), token);
        let internal_tx = self.internal_tx.clone();
        tokio::spawn(async move {
            match direct::start(port).await {
                Ok(session) => {
                    if internal_tx
                        .send(InternalEvent::DirectReady {
                            id: id.clone(),
                            token,
                            session: session.clone(),
                        })
                        .is_err()
                    {
                        let _ = session.stop().await;
                    }
                }
                Err(err) => {
                    let _ = internal_tx.send(InternalEvent::DirectFailed {
                        id,
                        token,
                        message: format!("{err:#}"),
                    });
                }
            }
        });
    }

    async fn stop_direct(&mut self, id: &ServerId) {
        self.direct_starting.remove(id);
        if let Some(session) = self.direct.remove(id) {
            if let Err(err) = session.stop().await {
                self.events.emit(DaemonEvent::Log {
                    id: id.clone(),
                    line: format!("[Direct] WARNING could not remove mapping: {err:#}"),
                });
            }
        }
        self.events.emit(DaemonEvent::DirectStopped { id: id.clone() });
    }

    fn renew_direct_mappings(&self) {
        let due: Vec<(ServerId, direct::Session)> = self
            .direct
            .iter()
            .filter(|(_, session)| session.renew_due())
            .map(|(id, session)| (id.clone(), session.clone()))
            .collect();
        for (id, session) in due {
            let events = self.events.clone();
            tokio::spawn(async move {
                if let Err(err) = session.renew().await {
                    events.emit(DaemonEvent::Log {
                        id,
                        line: format!("[Direct] WARNING could not renew mapping: {err:#}"),
                    });
                }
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
            self.events.emit(DaemonEvent::Status {
                id: id.clone(),
                status: ServerStatus::Online,
            });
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
        self.stop_direct(id).await;
        self.stop_community_invite(id);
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

    async fn kill_server(&mut self, id: &ServerId) {
        self.stop_direct(id).await;
        self.stop_community_invite(id);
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

        let mut community_errors = Vec::new();
        for (id, session) in self.community.iter_mut() {
            match session.child.try_wait() {
                Ok(Some(status)) => {
                    community_errors
                        .push((id.clone(), format!("Tailcat exited with status {status}.")));
                }
                Err(err) => {
                    community_errors
                        .push((id.clone(), format!("Cannot check Tailcat process: {err}")));
                }
                Ok(None)
                    if session.address.is_none()
                        && session.started_at.elapsed() >= COMMUNITY_START_TIMEOUT =>
                {
                    let _ = session.child.start_kill();
                    community_errors.push((
                        id.clone(),
                        format!(
                            "Tailcat did not create an address within {} seconds. Check that the executable and port are valid.",
                            COMMUNITY_START_TIMEOUT.as_secs()
                        ),
                    ));
                }
                Ok(None) => {}
            }
        }

        for (id, message) in community_errors {
            self.stop_community_session(&id);
            self.events
                .emit(DaemonEvent::CommunityInviteError { id, message });
        }
    }

    async fn handle_exit(&mut self, id: ServerId, status: std::process::ExitStatus) {
        self.stop_direct(&id).await;
        self.stop_community_invite(&id);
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
        let direct_ids: Vec<ServerId> = self.direct.keys().cloned().collect();
        for id in direct_ids {
            self.stop_direct(&id).await;
        }
        self.direct_starting.clear();
        let community_entries: Vec<registry::RegistryEntry> =
            self.community_entries.values().cloned().collect();
        for entry in &community_entries {
            self.discovery.remove(entry);
        }
        self.community_entries.clear();
        let community_ids: Vec<ServerId> = self.community.keys().cloned().collect();
        for id in community_ids {
            if let Some(registry_client) = self.registry.clone() {
                let _ = registry_client
                    .unregister(&registry::registry_id(&id))
                    .await;
            }
            if let Some(mut session) = self.community.remove(&id) {
                let _ = session.child.start_kill();
            }
        }
        self.community.clear();
        self.community_hosts.clear();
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
    };

    write_base_files(&dir, &config)?;

    let mut warning = None;

    if request.server_type == ServerType::Paper {
        progress("Looking up the latest PaperMC build...".to_string());
        let client = paper::http_client();

        match client {
            Ok(client) => match paper::fetch_latest_build(&client).await {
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
