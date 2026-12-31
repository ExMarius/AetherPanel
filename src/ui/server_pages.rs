//! Backups, Startup and Activity tabs of one server.

use eframe::egui::{self, RichText};

use crate::{
    app::ServerUi,
    models::{ServerConfig, ServerStatus, UiCommand},
    ui::theme,
};

/// Settings: rename (only the name changes) and delete (host only, server stopped).
pub fn settings(
    ui: &mut egui::Ui,
    server: &mut ServerUi,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<UiCommand>,
) {
    theme::tab_toolbar(
        ui,
        "Setări",
        "Numele serverului și ștergerea lui.",
        |_| {},
    );
    if server.settings_name.is_empty() {
        server.settings_name = server.config.name.clone();
    }
    let running = server.status.is_running();

    ui.scope(|ui| {
        ui.set_max_width(680.0);
        theme::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Numele serverului").strong().color(theme::TEXT));
            ui.label(
                RichText::new(
                    "Schimbă doar numele. Copiile de rezervă, permisiunile și folderul serverului rămân la fel.",
                )
                .small()
                .color(theme::TEXT_DIM),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut server.settings_name)
                        .hint_text("Numele serverului")
                        .desired_width(320.0),
                );
                let name = server.settings_name.trim().to_string();
                let can_rename = !name.is_empty() && name != server.config.name;
                if ui.add_enabled(can_rename, egui::Button::new("Redenumește")).clicked() {
                    server.config.name = name.clone();
                    let _ = cmd_tx.send(UiCommand::RenameServer {
                        id: server.id.clone(),
                        dir: server.dir.clone(),
                        name,
                    });
                }
            });
        });

        ui.add_space(12.0);

        theme::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Șterge serverul").strong().color(theme::RED));
            ui.label(
                RichText::new(
                    "Ștergerea îndepărtează folderul serverului. Este posibilă doar când serverul este oprit. Doar gazda poate șterge; invitații nu pot.",
                )
                .small()
                .color(theme::TEXT_DIM),
            );
            ui.add_space(6.0);
            ui.checkbox(&mut server.keep_backups, "Păstrează copiile de rezervă ale acestui server");
            ui.add_space(6.0);
            if running {
                ui.label(
                    RichText::new("Oprește mai întâi serverul.")
                        .small()
                        .color(theme::AMBER),
                );
            }
            ui.horizontal(|ui| {
                ui.add_enabled(
                    !running,
                    egui::TextEdit::singleline(&mut server.delete_confirm)
                        .hint_text(format!("Scrie „{}” ca să confirmi", server.config.name))
                        .desired_width(320.0),
                );
                let confirmed = server.delete_confirm.trim() == server.config.name.trim()
                    && !server.config.name.trim().is_empty();
                let can_delete = !running && confirmed;
                if ui
                    .add_enabled(
                        can_delete,
                        egui::Button::new(RichText::new("Șterge serverul").color(egui::Color32::WHITE))
                            .fill(theme::RED),
                    )
                    .clicked()
                {
                    let _ = cmd_tx.send(UiCommand::DeleteServer {
                        id: server.id.clone(),
                        dir: server.dir.clone(),
                        delete_backups: !server.keep_backups,
                    });
                    server.delete_confirm.clear();
                }
            });
        });
    });
}

/// Zip backups of the server folder: create, restore (server stopped), delete.
pub fn backups(
    ui: &mut egui::Ui,
    server: &mut ServerUi,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<UiCommand>,
) {
    if !server.backups_requested {
        server.backups_requested = true;
        let _ = cmd_tx.send(UiCommand::ListBackups {
            id: server.id.clone(),
            dir: server.dir.clone(),
        });
    }
    let running = server.status != ServerStatus::Offline;

    let mut create_backup = false;
    let mut refresh_backups = false;
    theme::tab_toolbar(
        ui,
        "Backup-uri",
        &format!(
            "Copii zip ale folderului serverului. Se păstrează ultimele {}."
            ,
            crate::backups::MAX_BACKUPS
        ),
        |ui| {
            if theme::small_secondary_button(ui, RichText::new("Actualizează"), true).clicked() {
                refresh_backups = true;
            }
            if theme::small_primary_button(
                ui,
                RichText::new("+ Copie nouă"),
                !running && !server.backup_busy,
            )
            .on_disabled_hover_text("Oprește mai întâi serverul.")
            .clicked()
            {
                create_backup = true;
            }
            if server.backup_busy {
                ui.spinner();
            }
        },
    );
    if create_backup {
        server.backup_busy = true;
        server.backup_error = None;
        let _ = cmd_tx.send(UiCommand::CreateBackup {
            id: server.id.clone(),
            dir: server.dir.clone(),
        });
    }
    if refresh_backups {
        let _ = cmd_tx.send(UiCommand::ListBackups {
            id: server.id.clone(),
            dir: server.dir.clone(),
        });
    }
    if running {
        ui.label(
            RichText::new("Serverul este pornit. Oprește-l ca să creezi sau să restabilești o copie.")
                .small()
                .color(theme::TEXT_FAINT),
        );
    }
    if let Some(error) = &server.backup_error {
        ui.label(RichText::new(error).small().color(theme::LOG_ERROR));
    }
    ui.add_space(8.0);

    if server.backups.is_empty() {
        ui.label(RichText::new("Nicio copie de rezervă încă.").small().color(theme::TEXT_FAINT));
        return;
    }

    let backups = server.backups.clone();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for backup in backups {
            theme::card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&backup.name).color(theme::TEXT));
                        ui.label(
                            RichText::new(crate::files::format_size(backup.size))
                                .small()
                                .color(theme::TEXT_DIM),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::small_danger_button(
                                ui,
                                RichText::new("Șterge"),
                                !server.backup_busy,
                            )
                            .clicked()
                            {
                                server.backup_busy = true;
                                let _ = cmd_tx.send(UiCommand::DeleteBackup {
                                    id: server.id.clone(),
                                    dir: server.dir.clone(),
                                    name: backup.name.clone(),
                                });
                            }
                            if server.pending_restore.as_deref() == Some(backup.name.as_str()) {
                                if theme::small_danger_button(
                                    ui,
                                    RichText::new("Confirmă restabilirea"),
                                    !running && !server.backup_busy,
                                )
                                .clicked()
                                {
                                    server.backup_busy = true;
                                    server.pending_restore = None;
                                    let _ = cmd_tx.send(UiCommand::RestoreBackup {
                                        id: server.id.clone(),
                                        dir: server.dir.clone(),
                                        name: backup.name.clone(),
                                    });
                                }
                                if ui.small_button("Anulează").clicked() {
                                    server.pending_restore = None;
                                }
                            } else if theme::small_secondary_button(
                                ui,
                                RichText::new("Restabilește"),
                                !running && !server.backup_busy,
                            )
                            .on_disabled_hover_text("Oprește mai întâi serverul.")
                            .clicked()
                            {
                                server.pending_restore = Some(backup.name.clone());
                            }
                        });
                    });
                });
            ui.add_space(4.0);
        }
    });
}

/// Editable Startup settings. Values are checked by `apply` before they reach server.toml.
#[derive(Debug, Clone, Default)]
pub struct StartupForm {
    pub java_path: String,
    pub ram_mb: String,
    pub jar_file: String,
    pub port: String,
    pub aikar_flags: bool,
    pub extra_args: String,
    pub error: Option<String>,
}

impl StartupForm {
    pub fn from_config(config: &ServerConfig) -> Self {
        Self {
            java_path: config.java_path.clone(),
            ram_mb: config.ram_mb.to_string(),
            jar_file: config.jar_file.clone(),
            port: config.port.to_string(),
            aikar_flags: config.aikar_flags,
            extra_args: config.extra_args.join(" "),
            error: None,
        }
    }

    /// Checks the form and returns the new config. Fields the form does not show are kept from `base`.
    pub fn apply(&self, base: &ServerConfig) -> Result<ServerConfig, String> {
        let java_path = self.java_path.trim();
        if java_path.is_empty() {
            return Err("Java path cannot be empty.".to_string());
        }
        let ram_mb: u64 = self
            .ram_mb
            .trim()
            .parse()
            .map_err(|_| "Memory must be a number of MB.".to_string())?;
        if !(512..=65_536).contains(&ram_mb) {
            return Err("Memory must be between 512 and 65536 MB.".to_string());
        }
        let jar_file = self.jar_file.trim();
        if jar_file.is_empty()
            || jar_file.contains('/')
            || jar_file.contains('\\')
            || !jar_file.to_ascii_lowercase().ends_with(".jar")
        {
            return Err("Server JAR must be a file name ending in .jar.".to_string());
        }
        let port: u16 = self
            .port
            .trim()
            .parse()
            .map_err(|_| "Port must be a number.".to_string())?;
        if port == 0 {
            return Err("Port must be between 1 and 65535.".to_string());
        }
        let mut config = base.clone();
        config.java_path = java_path.to_string();
        config.ram_mb = ram_mb;
        config.jar_file = jar_file.to_string();
        config.port = port;
        config.aikar_flags = self.aikar_flags;
        config.extra_args = self.extra_args.split_whitespace().map(str::to_string).collect();
        Ok(config)
    }
}

/// Startup settings of the server. Saved to server.toml; they apply on the next start.
pub fn startup(
    ui: &mut egui::Ui,
    server: &mut ServerUi,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<UiCommand>,
) {
    let mut save = false;
    let mut reset = false;
    theme::tab_toolbar(
        ui,
        "Pornire",
        "Setările se salvează în server.toml și se aplică la următoarea pornire.",
        |ui| {
            if theme::small_secondary_button(ui, RichText::new("Resetează"), true).clicked() {
                reset = true;
            }
            if theme::small_primary_button(ui, RichText::new("Salvează"), true).clicked() {
                save = true;
            }
        },
    );

    let mut form = server
        .startup_form
        .take()
        .unwrap_or_else(|| StartupForm::from_config(&server.config));

    egui::Grid::new("startup_grid").num_columns(2).spacing([24.0, 8.0]).show(ui, |ui| {
        ui.label(RichText::new("Cale Java").color(theme::TEXT_DIM));
        ui.add(egui::TextEdit::singleline(&mut form.java_path).desired_width(380.0));
        ui.end_row();
        ui.label(RichText::new("Memorie (MB)").color(theme::TEXT_DIM));
        ui.add(egui::TextEdit::singleline(&mut form.ram_mb).desired_width(120.0));
        ui.end_row();
        ui.label(RichText::new("Fișier JAR al serverului").color(theme::TEXT_DIM));
        ui.add(egui::TextEdit::singleline(&mut form.jar_file).desired_width(260.0));
        ui.end_row();
        ui.label(RichText::new("Port").color(theme::TEXT_DIM));
        ui.add(egui::TextEdit::singleline(&mut form.port).desired_width(120.0));
        ui.end_row();
        ui.label(RichText::new("Indicatori Aikar").color(theme::TEXT_DIM));
        ui.checkbox(&mut form.aikar_flags, "Folosește indicatorii JVM Aikar");
        ui.end_row();
        ui.label(RichText::new("Argumente suplimentare").color(theme::TEXT_DIM));
        ui.add(
            egui::TextEdit::singleline(&mut form.extra_args)
                .hint_text("separate prin spațiu")
                .desired_width(380.0),
        );
        ui.end_row();
    });

    if let Some(error) = &form.error {
        ui.label(RichText::new(error).small().color(theme::LOG_ERROR));
    }

    if reset {
        form = StartupForm::from_config(&server.config);
    }
    if save {
        match form.apply(&server.config) {
            Ok(config) => {
                form.error = None;
                server.config = config.clone();
                server.record("Setări de pornire salvate");
                let _ = cmd_tx.send(UiCommand::SaveStartup {
                    id: server.id.clone(),
                    dir: server.dir.clone(),
                    config,
                });
                form = StartupForm::from_config(&server.config);
            }
            Err(message) => form.error = Some(message),
        }
    }
    server.startup_form = Some(form);
}

/// Recent events of the server, newest first.
pub fn activity(ui: &mut egui::Ui, server: &ServerUi) {
    theme::tab_toolbar(
        ui,
        "Activitate",
        "Evenimentele recente ale serverului, cele mai noi primele.",
        |_| {},
    );
    if server.activity.is_empty() {
        ui.label(RichText::new("Nicio activitate încă.").small().color(theme::TEXT_FAINT));
        return;
    }
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for line in server.activity.iter().rev() {
            ui.label(RichText::new(line).small().monospace().color(theme::TEXT));
        }
    });
}

fn row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(RichText::new(label).color(theme::TEXT_DIM));
    ui.label(RichText::new(value).color(theme::TEXT));
    ui.end_row();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_form_is_checked_before_saving() {
        let base = ServerConfig::default();
        let mut form = StartupForm::from_config(&base);
        assert!(form.apply(&base).is_ok());

        form.ram_mb = "100".into();
        assert!(form.apply(&base).is_err());
        form.ram_mb = "2048".into();

        form.jar_file = "../evil.jar".into();
        assert!(form.apply(&base).is_err());
        form.jar_file = "paper.jar".into();

        form.port = "0".into();
        assert!(form.apply(&base).is_err());
        form.port = "25570".into();

        form.extra_args = "  -Dfoo=1   -Dbar=2 ".into();
        let config = form.apply(&base).unwrap();
        assert_eq!(config.ram_mb, 2048);
        assert_eq!(config.port, 25570);
        assert_eq!(config.extra_args, vec!["-Dfoo=1".to_string(), "-Dbar=2".to_string()]);
    }
}
