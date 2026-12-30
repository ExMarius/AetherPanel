//! Main area for the selected server: header, Start / Restart / Stop / Kill
//! buttons, live RAM/CPU cards and the console.

use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};

use crate::{
    app::{AetherApp, ServerTab},
    models::{ServerStatus, UiCommand},
    ui::{console, files, theme},
};

pub fn show(ui: &mut egui::Ui, app: &mut AetherApp) {
    if app.remote_page {
        egui::ScrollArea::vertical().show(ui, |ui| {
            let servers: Vec<(String, String)> = app
                .servers
                .iter()
                .map(|server| (server.id.clone(), server.config.name.clone()))
                .collect();
            crate::ui::remote_access::show(ui, &servers);
        });
        return;
    }

    let Some(index) = app
        .servers
        .iter()
        .position(|server| app.selected.as_deref() == Some(server.id.as_str()))
    else {
        show_empty(ui, app);
        return;
    };

    let cmd_tx = app.cmd_tx.clone();
    let server = &mut app.servers[index];
    let status = server.status;

    // ---- header: name, status badge, action buttons ----
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(&server.config.name)
                .size(22.0)
                .strong()
                .color(theme::TEXT),
        );
        status_badge(ui, status);

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if action_button(ui, "Kill", theme::RED, status.is_running()) {
                let _ = cmd_tx.send(UiCommand::Kill {
                    id: server.id.clone(),
                });
            }
            if action_button(
                ui,
                "Stop",
                theme::AMBER,
                matches!(status, ServerStatus::Starting | ServerStatus::Online),
            ) {
                let _ = cmd_tx.send(UiCommand::Stop {
                    id: server.id.clone(),
                });
            }
            if action_button(ui, "Restart", theme::ACCENT, status.is_running()) {
                let _ = cmd_tx.send(UiCommand::Restart {
                    id: server.id.clone(),
                    dir: server.dir.clone(),
                    config: server.config.clone(),
                });
            }
            if action_button(ui, "Start", theme::GREEN, status == ServerStatus::Offline) {
                let _ = cmd_tx.send(UiCommand::Start {
                    id: server.id.clone(),
                    dir: server.dir.clone(),
                    config: server.config.clone(),
                });
            }
        });
    });

    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "{} · {} MB RAM · port {} · {}",
                server.config.server_type.label(),
                server.config.ram_mb,
                server.config.port,
                server.dir.display()
            ))
            .small()
            .color(theme::TEXT_FAINT),
        );
    });

    ui.add_space(8.0);

    // ---- server menu: Pterodactyl-style order, one underline for the open page ----
    // The menu stays at the same height on every page, so the tabs do not jump.
    server_nav(ui, &mut server.tab);
    ui.add_space(4.0);

    match server.tab {
        ServerTab::Console => {
            console::page(ui, server, &cmd_tx);
        }
        ServerTab::Files => {
            let files_height = (ui.available_height() - 44.0).max(120.0);
            files::show(
                ui,
                server,
                &mut app.file_browser,
                &mut app.editor,
                &cmd_tx,
                files_height,
            );
        }
        ServerTab::Players => {
            crate::ui::players::show(ui, server, &cmd_tx);
        }
        ServerTab::Backups => {
            crate::ui::server_pages::backups(ui, server, &cmd_tx);
        }
        ServerTab::Startup => {
            crate::ui::server_pages::startup(ui, server, &cmd_tx);
        }
        ServerTab::Settings => {
            crate::ui::server_pages::settings(ui, server, &cmd_tx);
        }
        ServerTab::Activity => {
            crate::ui::server_pages::activity(ui, server);
        }
        ServerTab::Community => {
            crate::ui::community::show(ui, server, &cmd_tx);
        }
    }
}

/// Pages of one server, in the order of the menu. Only pages that exist are listed.
const SERVER_PAGES: [(ServerTab, &str); 8] = [
    (ServerTab::Console, "Console"),
    (ServerTab::Files, "Files"),
    (ServerTab::Players, "Players"),
    (ServerTab::Backups, "Backups"),
    (ServerTab::Startup, "Startup"),
    (ServerTab::Settings, "Settings"),
    (ServerTab::Activity, "Activity"),
    (ServerTab::Community, "Community"),
];

fn server_nav(ui: &mut egui::Ui, current: &mut ServerTab) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        for (tab, label) in SERVER_PAGES {
            let selected = *current == tab;
            let response = ui.selectable_value(current, tab, RichText::new(label).strong().color(
                if selected { theme::TEXT } else { theme::TEXT_DIM },
            ));
            if selected {
                let rect = response.rect;
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom() + 2.0,
                    Stroke::new(2.0, theme::ACCENT),
                );
            }
        }
    });
    ui.add(egui::Separator::default().spacing(4.0));
}

fn show_empty(ui: &mut egui::Ui, app: &mut AetherApp) {
    let mut open_create = false;
    ui.centered_and_justified(|ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.30);
            ui.label(
                RichText::new("No server selected")
                    .size(22.0)
                    .strong()
                    .color(theme::TEXT),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new("Create a new Paper server or open an existing folder structure.")
                    .color(theme::TEXT_DIM),
            );
            ui.add_space(12.0);
            if ui
                .add(
                    egui::Button::new(RichText::new("+ New Server").color(Color32::WHITE))
                        .fill(theme::ACCENT),
                )
                .clicked()
            {
                open_create = true;
            }
        });
    });
    if open_create {
        app.open_create_dialog();
    }
}

fn status_badge(ui: &mut egui::Ui, status: ServerStatus) {
    let color = theme::status_color(status);
    egui::Frame::new()
        .fill(color.gamma_multiply(0.16))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.6)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(9, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(status.label()).small().strong().color(color));
        });
}

fn action_button(ui: &mut egui::Ui, label: &str, color: Color32, enabled: bool) -> bool {
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).color(Color32::WHITE))
            .fill(color.gamma_multiply(if enabled { 0.85 } else { 1.0 }))
            .min_size(egui::vec2(76.0, 30.0)),
    )
    .clicked()
}
