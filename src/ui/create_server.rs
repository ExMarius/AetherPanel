//! "New Server" dialog, egg-style creation (Paper download or basic structure)
//! and the progress window shown while the runtime downloads/builds it.

use std::path::Path;

use eframe::egui::{self, RichText};

use crate::{
    app::AetherApp,
    config::slugify,
    models::{CreateRequest, ServerType},
    ui::theme,
};

pub struct CreateDialog {
    pub name: String,
    pub ram_mb: u64,
    pub port: u16,
    pub base_dir: String,
    pub server_type: ServerType,
    pub aikar_flags: bool,
    pub java_path: String,
    pub error: Option<String>,
}

impl CreateDialog {
    pub fn new(default_dir: &Path) -> Self {
        Self {
            name: String::new(),
            ram_mb: 2048,
            port: 25565,
            base_dir: default_dir.display().to_string(),
            server_type: ServerType::Paper,
            aikar_flags: false,
            java_path: "java".to_string(),
            error: None,
        }
    }

    pub fn from_request(request: &CreateRequest, error: String) -> Self {
        Self {
            name: request.name.clone(),
            ram_mb: request.ram_mb,
            port: request.port,
            base_dir: request.base_dir.display().to_string(),
            server_type: request.server_type,
            aikar_flags: request.aikar_flags,
            java_path: request.java_path.clone(),
            error: Some(error),
        }
    }
}

pub fn show(ctx: &egui::Context, app: &mut AetherApp) {
    show_progress(ctx, app);

    if app.create_dialog.is_none() {
        return;
    }

    let mut submit = false;
    let mut cancel = false;
    let mut browse = false;

    if let Some(dialog) = app.create_dialog.as_mut() {
        egui::Window::new("New Server")
            .collapsible(false)
            .resizable(false)
            .default_width(480.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_width(480.0);

                ui.label(RichText::new("Server name").small().color(theme::TEXT_DIM));
                ui.add(
                    egui::TextEdit::singleline(&mut dialog.name)
                        .hint_text("e.g. Survival SMP")
                        .desired_width(f32::INFINITY),
                );

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Memory (RAM)").small().color(theme::TEXT_DIM));
                        ui.add(
                            egui::DragValue::new(&mut dialog.ram_mb)
                                .range(256..=65_536)
                                .speed(128)
                                .suffix(" MB"),
                        );
                    });
                    ui.add_space(18.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("Port").small().color(theme::TEXT_DIM));
                        ui.add(
                            egui::DragValue::new(&mut dialog.port)
                                .range(1..=65_535)
                                .speed(1),
                        );
                    });
                });

                ui.add_space(6.0);
                ui.label(
                    RichText::new("Server folder")
                        .small()
                        .color(theme::TEXT_DIM),
                );
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 92.0).max(120.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut dialog.base_dir).desired_width(width),
                    );
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Browse...").color(theme::TEXT))
                                .min_size(egui::vec2(84.0, 30.0)),
                        )
                        .clicked()
                    {
                        browse = true;
                    }
                });

                let preview_name = if dialog.name.trim().is_empty() {
                    "server"
                } else {
                    dialog.name.trim()
                };
                ui.label(
                    RichText::new(format!(
                        "New server folder: <chosen folder>/{}",
                        slugify(preview_name)
                    ))
                    .small()
                    .color(theme::TEXT_FAINT),
                );

                ui.add_space(8.0);
                ui.label(
                    RichText::new("Server type")
                        .small()
                        .color(theme::TEXT_DIM),
                );
                ui.horizontal(|ui| {
                    ui.selectable_value(
                        &mut dialog.server_type,
                        ServerType::Paper,
                        "Paper (latest)",
                    );
                    ui.selectable_value(
                        &mut dialog.server_type,
                        ServerType::Basic,
                        "Basic (empty structure)",
                    );
                });
                ui.label(
                    RichText::new(match dialog.server_type {
                        ServerType::Paper => {
                            "Downloads the latest PaperMC build as server.jar and accepts eula.txt automatically."
                        }
                        ServerType::Basic => {
                            "Creates eula.txt and server.properties only. Add your own server.jar before starting."
                        }
                    })
                    .small()
                    .color(theme::TEXT_FAINT),
                );

                ui.add_space(6.0);
                ui.checkbox(
                    &mut dialog.aikar_flags,
                    "Use Aikar's flags (G1GC) instead of the default Generational ZGC flags",
                );

                ui.collapsing("Advanced", |ui| {
                    ui.label(RichText::new("Java executable").small().color(theme::TEXT_DIM));
                    ui.add(
                        egui::TextEdit::singleline(&mut dialog.java_path)
                            .hint_text("java")
                            .desired_width(f32::INFINITY),
                    );
                    ui.label(
                        RichText::new("Use the full path if 'java' is not in PATH (e.g. C:\\Program Files\\Java\\bin\\java.exe).")
                            .small()
                            .color(theme::TEXT_FAINT),
                    );
                });

                if let Some(error) = &dialog.error {
                    ui.add_space(6.0);
                    ui.label(RichText::new(error).color(theme::LOG_ERROR));
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Create Server").color(egui::Color32::WHITE),
                            )
                            .fill(theme::ACCENT)
                            .min_size(egui::vec2(120.0, 32.0)),
                        )
                        .clicked()
                    {
                        submit = true;
                    }
                    if ui
                        .add(egui::Button::new(RichText::new("Cancel").color(theme::TEXT_DIM)))
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            });
    }

    if browse {
        if let Some(dialog) = app.create_dialog.as_ref() {
            let typed = std::path::PathBuf::from(dialog.base_dir.trim());
            let start = if typed.is_dir() {
                typed
            } else {
                app.paths.default_servers_dir.clone()
            };
            app.folder_picker = Some(crate::ui::folder_picker::FolderPicker::new(start));
        }
    }

    if cancel {
        app.create_dialog = None;
        app.folder_picker = None;
    }

    if submit {
        app.submit_create();
    }
}

fn show_progress(ctx: &egui::Context, app: &AetherApp) {
    let Some(creating) = app.creating.as_ref() else {
        return;
    };

    egui::Window::new("Creating server")
        .collapsible(false)
        .resizable(false)
        .default_width(420.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_width(420.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new(format!("Creating '{}'", creating.name))
                        .strong()
                        .color(theme::TEXT),
                );
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new(&creating.progress)
                    .small()
                    .color(theme::TEXT_DIM),
            );
        });
}
