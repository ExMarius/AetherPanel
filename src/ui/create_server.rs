//! "New Server" dialog, egg-style creation (Paper download or basic structure)
//! and the progress window shown while the runtime downloads/builds it.

use std::path::Path;

use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};

use crate::{
    app::AetherApp,
    config::slugify,
    models::{CreateRequest, ServerType},
    ui::{theme, widgets},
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
            .default_width(540.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(theme::dialog_frame())
            .show(ctx, |ui| {
                ui.set_width(540.0);

                ui.label(
                    RichText::new("Set the basics now. You can edit server.toml later.")
                        .small()
                        .color(theme::TEXT_DIM),
                );
                ui.add_space(10.0);

                section(ui, "GENERAL", |ui| {
                    field_label(ui, "Server name");
                    ui.add(
                        egui::TextEdit::singleline(&mut dialog.name)
                            .hint_text("e.g. Survival SMP")
                            .desired_width(f32::INFINITY),
                    );

                    ui.add_space(9.0);
                    let half = ((ui.available_width() - 16.0) / 2.0).max(120.0);
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(half);
                            field_label(ui, "Memory (RAM)");
                            ui.add(
                                egui::DragValue::new(&mut dialog.ram_mb)
                                    .range(256..=65_536)
                                    .speed(128)
                                    .suffix(" MB"),
                            );
                        });
                        ui.add_space(16.0);
                        ui.vertical(|ui| {
                            ui.set_width(half);
                            field_label(ui, "Port");
                            ui.add(
                                egui::DragValue::new(&mut dialog.port)
                                    .range(1..=65_535)
                                    .speed(1),
                            );
                        });
                    });

                    ui.add_space(9.0);
                    field_label(ui, "Server folder");
                    ui.horizontal(|ui| {
                        let width = (ui.available_width() - 92.0).max(120.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut dialog.base_dir)
                                .desired_width(width),
                        );
                        if widgets::button(
                            ui,
                            "Browse...",
                            widgets::Kind::Secondary,
                            true,
                            egui::vec2(84.0, 30.0),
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
                        .size(10.5)
                        .color(theme::TEXT_FAINT),
                    );
                });

                section(ui, "SERVER TYPE", |ui| {
                    let gap = 10.0;
                    let card_width = ((ui.available_width() - gap) / 2.0).max(140.0);
                    ui.horizontal(|ui| {
                        type_card(
                            ui,
                            card_width,
                            &mut dialog.server_type,
                            ServerType::Paper,
                            "Paper",
                            "Latest PaperMC build. server.jar and EULA are prepared automatically.",
                        );
                        ui.add_space(gap);
                        type_card(
                            ui,
                            card_width,
                            &mut dialog.server_type,
                            ServerType::Basic,
                            "Basic",
                            "Empty structure with eula.txt and server.properties only.",
                        );
                    });
                    ui.add_space(8.0);
                    ui.checkbox(
                        &mut dialog.aikar_flags,
                        RichText::new(
                            "Use Aikar's flags (G1GC) instead of the default ZGC flags",
                        )
                        .small()
                        .color(theme::TEXT_DIM),
                    );
                });

                egui::CollapsingHeader::new(
                    RichText::new("Advanced options")
                        .small()
                        .strong()
                        .color(theme::TEXT_DIM),
                )
                .show(ui, |ui| {
                    field_label(ui, "Java executable");
                    ui.add(
                        egui::TextEdit::singleline(&mut dialog.java_path)
                            .hint_text("java")
                            .desired_width(f32::INFINITY),
                    );
                    ui.label(
                        RichText::new(
                            "Use the full path if 'java' is not in PATH (e.g. C:\\Program Files\\Java\\bin\\java.exe).",
                        )
                        .size(10.5)
                        .color(theme::TEXT_FAINT),
                    );
                });

                if let Some(error) = &dialog.error {
                    ui.add_space(8.0);
                    egui::Frame::new()
                        .fill(Color32::from_rgb(48, 20, 24))
                        .stroke(Stroke::new(1.0, theme::RED.gamma_multiply(0.45)))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(error).small().color(theme::LOG_ERROR));
                        });
                }

                ui.add_space(12.0);
                ui.separator();
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::button(
                            ui,
                            "Cancel",
                            widgets::Kind::Secondary,
                            true,
                            egui::vec2(88.0, 34.0),
                        )
                        .clicked()
                        {
                            cancel = true;
                        }
                        if widgets::button(
                            ui,
                            "Create Server",
                            widgets::Kind::Primary,
                            true,
                            egui::vec2(128.0, 34.0),
                        )
                        .clicked()
                        {
                            submit = true;
                        }
                    });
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

fn section(ui: &mut egui::Ui, title: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    ui.label(
        RichText::new(title)
            .size(10.5)
            .strong()
            .color(theme::TEXT_FAINT),
    );
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(theme::BG_CARD)
        .stroke(Stroke::new(1.0, theme::BORDER_SOFT))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
    ui.add_space(10.0);
}

fn field_label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).small().color(theme::TEXT_DIM));
}

fn type_card(
    ui: &mut egui::Ui,
    width: f32,
    selected: &mut ServerType,
    value: ServerType,
    title: &str,
    description: &str,
) {
    let active = *selected == value;
    let fill = if active {
        theme::ACCENT_SOFT
    } else {
        theme::BG_CONSOLE
    };
    let stroke = Stroke::new(
        1.0,
        if active {
            theme::ACCENT
        } else {
            theme::BORDER
        },
    );
    let response = egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 9))
        .show(ui, |ui| {
            ui.vertical(|ui| {
                ui.set_width((width - 22.0).max(80.0));
                ui.set_min_height(58.0);
                ui.horizontal(|ui| {
                    let color = if active {
                        theme::ACCENT_HOVER
                    } else {
                        theme::TEXT_DIM
                    };
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                    ui.painter()
                        .circle_stroke(rect.center(), 4.0, Stroke::new(1.5, color));
                    if active {
                        ui.painter().circle_filled(rect.center(), 2.0, color);
                    }
                    ui.label(
                        RichText::new(title)
                            .strong()
                            .color(if active { theme::TEXT } else { theme::TEXT_DIM }),
                    );
                });
                ui.label(
                    RichText::new(description)
                        .size(10.5)
                        .color(theme::TEXT_FAINT),
                );
            });
        })
        .response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        *selected = value;
    }
}

fn show_progress(ctx: &egui::Context, app: &AetherApp) {
    let Some(creating) = app.creating.as_ref() else {
        return;
    };

    egui::Window::new("Creating server")
        .collapsible(false)
        .resizable(false)
        .default_width(430.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(theme::dialog_frame())
        .show(ctx, |ui| {
            ui.set_width(430.0);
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
