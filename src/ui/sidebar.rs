//! Left sidebar: brand, update banner, "New Server" button, online overview
//! and the live server list with compact resource bars.

use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};

use crate::{
    app::AetherApp,
    models::{ServerId, ServerStatus},
    ui::{theme, widgets},
};

pub fn show(ui: &mut egui::Ui, app: &mut AetherApp) {
    // ---- brand row ----
    ui.horizontal(|ui| {
        widgets::brand_mark(ui, 34.0);
        ui.add_space(2.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(
                RichText::new("AetherPanel")
                    .size(18.0)
                    .strong()
                    .color(theme::TEXT),
            );
            ui.label(
                RichText::new("Server management")
                    .size(10.5)
                    .color(theme::TEXT_FAINT),
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                    .size(10.5)
                    .color(theme::TEXT_FAINT),
            );
        });
    });

    // ---- auto-updater banner ----
    if let Some(info) = app.update_available.clone() {
        ui.add_space(12.0);
        egui::Frame::new()
            .fill(Color32::from_rgb(44, 35, 14))
            .stroke(Stroke::new(1.0, theme::AMBER.gamma_multiply(0.45)))
            .corner_radius(CornerRadius::same(9))
            .inner_margin(Margin::symmetric(10, 9))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(7.0, 7.0), egui::Sense::hover());
                    ui.painter().circle_filled(rect.center(), 3.5, theme::AMBER);
                    ui.label(
                        RichText::new(format!("Update available · v{}", info.version))
                            .small()
                            .strong()
                            .color(theme::AMBER),
                    );
                });
                ui.add_space(3.0);
                ui.label(
                    RichText::new("A new AetherPanel version is ready to install.")
                        .size(10.5)
                        .color(theme::TEXT_DIM),
                );
                ui.add_space(7.0);
                if widgets::button(
                    ui,
                    "Update now",
                    widgets::Kind::Warning,
                    true,
                    egui::vec2(ui.available_width(), 28.0),
                )
                .on_hover_text("Download the new version and restart AetherPanel")
                .clicked()
                {
                    app.update_confirm = true;
                }
            });
        if let Some(error) = app.update_error.clone() {
            ui.add_space(4.0);
            ui.label(RichText::new(error).small().color(theme::LOG_ERROR));
        }
    }

    ui.add_space(12.0);

    // ---- new server button ----
    let can_create = app.creating.is_none();
    if widgets::button(
        ui,
        "+  New Server",
        widgets::Kind::Primary,
        can_create,
        egui::vec2(ui.available_width(), 34.0),
    )
    .clicked()
    {
        app.open_create_dialog();
    }

    ui.add_space(14.0);

    // ---- server list header ----
    let online = app
        .servers
        .iter()
        .filter(|server| server.status == ServerStatus::Online)
        .count();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("SERVERS · {}", app.servers.len()))
                .size(10.5)
                .strong()
                .color(theme::TEXT_FAINT),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if online > 0 {
                ui.label(
                    RichText::new(format!("{online} online"))
                        .size(10.5)
                        .color(theme::GREEN),
                );
            }
        });
    });
    ui.add_space(2.0);

    let mut clicked: Option<ServerId> = None;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if app.servers.is_empty() {
                ui.add_space(6.0);
                egui::Frame::new()
                    .fill(theme::BG_CARD)
                    .stroke(Stroke::new(1.0, theme::BORDER_SOFT))
                    .corner_radius(CornerRadius::same(9))
                    .inner_margin(Margin::symmetric(12, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("No servers yet")
                                .small()
                                .strong()
                                .color(theme::TEXT_DIM),
                        );
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new("Click \"+ New Server\" to create your first one.")
                                .size(10.5)
                                .color(theme::TEXT_FAINT),
                        );
                    });
            }

            for server in &app.servers {
                let selected = app.selected.as_deref() == Some(server.id.as_str());
                let fill = if selected {
                    theme::ACCENT_SOFT
                } else {
                    theme::BG_CARD
                };
                let stroke = if selected {
                    Stroke::new(1.0, theme::ACCENT)
                } else {
                    Stroke::new(1.0, theme::BORDER_SOFT)
                };

                let response = egui::Frame::new()
                    .fill(fill)
                    .stroke(stroke)
                    .corner_radius(CornerRadius::same(9))
                    .inner_margin(Margin::symmetric(10, 9))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());

                        ui.horizontal(|ui| {
                            let color = theme::status_color(server.status);
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(10.0, 10.0),
                                egui::Sense::hover(),
                            );
                            ui.painter()
                                .circle_filled(rect.center(), 5.5, color.gamma_multiply(0.22));
                            ui.painter().circle_filled(rect.center(), 3.0, color);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&server.config.name)
                                        .strong()
                                        .color(theme::TEXT),
                                )
                                .truncate(),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new(format!(":{}", server.config.port))
                                            .size(10.5)
                                            .color(theme::TEXT_FAINT),
                                    );
                                },
                            );
                        });

                        let detail = if server.status == ServerStatus::Offline {
                            format!(
                                "Offline · {} · {} MB",
                                server.config.server_type.label(),
                                server.config.ram_mb
                            )
                        } else {
                            format!(
                                "{} · {:.0} MB · {:.1}% CPU",
                                server.status.label(),
                                server.ram_bytes as f64 / 1_048_576.0,
                                server.cpu_percent
                            )
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(detail).size(10.5).color(theme::TEXT_DIM),
                            )
                            .truncate(),
                        );

                        if server.status.is_running() {
                            ui.add_space(6.0);
                            let memory_fraction = (server.ram_bytes as f64 / 1_048_576.0
                                / server.config.ram_mb.max(1) as f64)
                                .clamp(0.0, 1.0) as f32;
                            mini_bar(ui, memory_fraction, theme::ACCENT);
                            ui.add_space(3.0);
                            mini_bar(
                                ui,
                                (server.cpu_percent / 100.0).clamp(0.0, 1.0),
                                theme::GREEN,
                            );
                        }
                    })
                    .response
                    .interact(egui::Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);

                if response.hovered() && !selected {
                    ui.painter().rect_stroke(
                        response.rect,
                        CornerRadius::same(9),
                        Stroke::new(1.0, theme::BORDER),
                        egui::StrokeKind::Inside,
                    );
                }
                if response.clicked() {
                    clicked = Some(server.id.clone());
                }

                ui.add_space(6.0);
            }
        });

    if let Some(id) = clicked {
        app.selected = Some(id);
    }
}

fn mini_bar(ui: &mut egui::Ui, fraction: f32, color: Color32) {
    let width = ui.available_width().max(1.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 3.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(2), theme::BORDER_SOFT);
    let filled = egui::Rect::from_min_size(
        rect.min,
        egui::vec2(width * fraction.clamp(0.0, 1.0), rect.height()),
    );
    painter.rect_filled(filled, CornerRadius::same(2), color);
}
