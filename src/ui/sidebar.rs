//! Left sidebar: app title, "New Server" button and the live server list.

use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};

use crate::{
    app::AetherApp,
    models::{ServerId, ServerStatus},
    ui::theme,
};

pub fn show(ui: &mut egui::Ui, app: &mut AetherApp) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("AetherPanel")
                .size(20.0)
                .strong()
                .color(theme::TEXT),
        );
    });
    ui.label(
        RichText::new("Minecraft server manager")
            .small()
            .color(theme::TEXT_FAINT),
    );
    if ui
        .add(egui::Button::new(RichText::new("Log out").small().color(theme::TEXT_DIM)).frame(false))
        .clicked()
    {
        app.login.lock();
    }

    // ---- auto-updater banner ----
    if let Some(info) = app.update_available.clone() {
        ui.add_space(8.0);
        if ui
            .add(
                egui::Button::new(
                    RichText::new(format!("Update disponibil (v{})", info.version))
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(theme::AMBER)
                .min_size(egui::vec2(ui.available_width(), 30.0)),
            )
            .on_hover_text("Download the new version and restart AetherPanel")
            .clicked()
        {
            app.update_confirm = true;
        }
        if let Some(error) = app.update_error.clone() {
            ui.label(RichText::new(error).small().color(theme::LOG_ERROR));
        }
    }

    ui.add_space(10.0);

    let can_create = app.creating.is_none();
    if ui
        .add_enabled(
            can_create,
            egui::Button::new(RichText::new("+ New Server").color(Color32::WHITE))
                .fill(theme::ACCENT)
                .min_size(egui::vec2(ui.available_width(), 32.0)),
        )
        .clicked()
    {
        app.open_create_dialog();
    }

    ui.add_space(6.0);
    let remote_active = app.remote_page;
    if ui
        .add(
            egui::Button::new(RichText::new("Remote access").color(if remote_active {
                theme::TEXT
            } else {
                theme::TEXT_DIM
            }))
            .fill(if remote_active {
                theme::ACCENT_SOFT
            } else {
                theme::BG_CARD
            })
            .stroke(if remote_active {
                Stroke::new(1.0, theme::ACCENT)
            } else {
                Stroke::NONE
            })
            .min_size(egui::vec2(ui.available_width(), 30.0)),
        )
        .clicked()
    {
        app.remote_page = true;
    }

    ui.add_space(12.0);
    ui.label(
        RichText::new(format!("SERVERS ({})", app.servers.len()))
            .small()
            .strong()
            .color(theme::TEXT_FAINT),
    );
    ui.add_space(2.0);

    let mut clicked: Option<ServerId> = None;

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if app.servers.is_empty() {
                ui.add_space(10.0);
                ui.label(
                    RichText::new("No servers yet.\nClick \"+ New Server\" to create one.")
                        .small()
                        .color(theme::TEXT_DIM),
                );
            }

            for server in &app.servers {
                let selected = app.selected.as_deref() == Some(server.id.as_str());
                let fill = if selected {
                    theme::ACCENT_SOFT
                } else {
                    Color32::TRANSPARENT
                };
                let stroke = if selected {
                    Stroke::new(1.0, theme::ACCENT)
                } else {
                    Stroke::NONE
                };

                let response = egui::Frame::new()
                    .fill(fill)
                    .stroke(stroke)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());

                        ui.horizontal(|ui| {
                            let (dot_rect, _) = ui.allocate_exact_size(
                                egui::vec2(9.0, 9.0),
                                egui::Sense::hover(),
                            );
                            ui.painter().circle_filled(
                                dot_rect.center(),
                                4.5,
                                theme::status_color(server.status),
                            );
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&server.config.name)
                                        .strong()
                                        .color(theme::TEXT),
                                )
                                .truncate(),
                            );
                        });

                        let detail = if server.status == ServerStatus::Offline {
                            format!("{} · {} MB", server.status.label(), server.config.ram_mb)
                        } else {
                            format!(
                                "{} · {:.0} MB · {:.1}% CPU",
                                server.status.label(),
                                server.ram_bytes as f64 / 1_048_576.0,
                                server.cpu_percent
                            )
                        };
                        ui.add(egui::Label::new(RichText::new(detail).small().color(theme::TEXT_DIM)).truncate());
                    })
                    .response
                    .interact(egui::Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);

                if response.clicked() {
                    clicked = Some(server.id.clone());
                }

                ui.add_space(4.0);
            }
        });

    if let Some(id) = clicked {
        app.selected = Some(id);
        app.remote_page = false;
    }
}
