//! Main area for the selected server: breadcrumb header, power actions,
//! live resource cards and the Console / Files / Community tabs.

use eframe::egui::{self, RichText};

use crate::{
    app::{AetherApp, ServerTab},
    models::{ServerStatus, UiCommand},
    ui::{community, console, files, theme, widgets},
};

pub fn show(ui: &mut egui::Ui, app: &mut AetherApp) {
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

    // ---- breadcrumb ----
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(
            RichText::new("SERVERS")
                .small()
                .strong()
                .color(theme::TEXT_FAINT),
        );
        ui.label(RichText::new("/").small().color(theme::TEXT_FAINT));
        ui.label(
            RichText::new(server.config.server_type.label().to_uppercase())
                .small()
                .strong()
                .color(theme::ACCENT_HOVER),
        );
    });
    ui.add_space(2.0);

    // ---- title, status badge and power actions ----
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(&server.config.name)
                .size(24.0)
                .strong()
                .color(theme::TEXT),
        );
        ui.add_space(2.0);
        widgets::status_badge(ui, status);

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::button(
                ui,
                "Kill",
                widgets::Kind::Danger,
                status.is_running(),
                egui::vec2(68.0, 32.0),
            )
            .clicked()
            {
                let _ = cmd_tx.send(UiCommand::Kill {
                    id: server.id.clone(),
                });
            }
            if widgets::button(
                ui,
                "Stop",
                widgets::Kind::Warning,
                matches!(status, ServerStatus::Starting | ServerStatus::Online),
                egui::vec2(68.0, 32.0),
            )
            .clicked()
            {
                let _ = cmd_tx.send(UiCommand::Stop {
                    id: server.id.clone(),
                });
            }
            if widgets::button(
                ui,
                "Restart",
                widgets::Kind::Secondary,
                status.is_running(),
                egui::vec2(78.0, 32.0),
            )
            .clicked()
            {
                let _ = cmd_tx.send(UiCommand::Restart {
                    id: server.id.clone(),
                    dir: server.dir.clone(),
                    config: server.config.clone(),
                });
            }
            if widgets::button(
                ui,
                "Start",
                widgets::Kind::Success,
                status == ServerStatus::Offline,
                egui::vec2(76.0, 32.0),
            )
            .clicked()
            {
                let _ = cmd_tx.send(UiCommand::Start {
                    id: server.id.clone(),
                    dir: server.dir.clone(),
                    config: server.config.clone(),
                });
            }
        });
    });

    // ---- metadata chips ----
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
        widgets::chip(
            ui,
            &format!("{} MB RAM", server.config.ram_mb),
            theme::TEXT_DIM,
        );
        widgets::chip(
            ui,
            &format!("Port {}", server.config.port),
            theme::ACCENT_HOVER,
        );
        widgets::chip(ui, server.config.server_type.label(), theme::GREEN);
        widgets::chip(
            ui,
            &format!("Java: {}", short_path(&server.config.java_path)),
            theme::TEXT_FAINT,
        );
    });

    ui.add_space(12.0);

    // ---- live resource cards ----
    let running = status.is_running();
    let used_mb = if running {
        server.ram_bytes as f64 / 1_048_576.0
    } else {
        0.0
    };
    let allocated_mb = server.config.ram_mb.max(1) as f64;
    let memory_ratio = (used_mb / allocated_mb).clamp(0.0, 1.0);
    let memory_text = if running {
        format!("{used_mb:.1} / {} MB", server.config.ram_mb)
    } else {
        format!("— / {} MB", server.config.ram_mb)
    };
    let memory_detail = if running {
        format!("{:.0}% of allocated memory", memory_ratio * 100.0)
    } else {
        format!("{} MB reserved", server.config.ram_mb)
    };
    let memory_color = if memory_ratio > 0.9 {
        theme::RED
    } else if memory_ratio > 0.75 {
        theme::AMBER
    } else {
        theme::ACCENT
    };

    let cpu_text = if running {
        format!("{:.1}%", server.cpu_percent)
    } else {
        "—".to_string()
    };
    let cpu_color = if server.cpu_percent > 85.0 {
        theme::RED
    } else if server.cpu_percent > 60.0 {
        theme::AMBER
    } else {
        theme::GREEN
    };

    let card_width = ((ui.available_width() - 24.0) / 3.0).max(160.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;

        widgets::stat_card(
            ui,
            card_width,
            "MEMORY",
            &memory_text,
            &memory_detail,
            running.then_some(memory_ratio as f32),
            memory_color,
            running.then_some(&server.ram_history),
            Some(allocated_mb as f32),
        );
        widgets::stat_card(
            ui,
            card_width,
            "CPU",
            &cpu_text,
            "Java process usage",
            running.then_some((server.cpu_percent / 100.0).clamp(0.0, 1.0)),
            cpu_color,
            running.then_some(&server.cpu_history),
            Some(100.0),
        );
        widgets::stat_card(
            ui,
            card_width,
            "RUNTIME",
            server.config.server_type.label(),
            &format!(
                "Port {} · {}",
                server.config.port,
                short_path(&server.config.java_path)
            ),
            None,
            theme::TEXT_FAINT,
            None,
            None,
        );
    });

    ui.add_space(12.0);

    // ---- tabs ----
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        if widgets::tab_button(ui, server.tab == ServerTab::Console, "Console").clicked() {
            server.tab = ServerTab::Console;
        }
        if widgets::tab_button(ui, server.tab == ServerTab::Files, "Files").clicked() {
            server.tab = ServerTab::Files;
        }
        if widgets::tab_button(ui, server.tab == ServerTab::Community, "Community").clicked() {
            server.tab = ServerTab::Community;
        }
    });
    ui.separator();
    ui.add_space(4.0);

    match server.tab {
        ServerTab::Console => {
            console::show(ui, server, &cmd_tx, ui.available_height());
        }
        ServerTab::Files => {
            let files_height = (ui.available_height() - 54.0).max(140.0);
            files::show(
                ui,
                server,
                &mut app.file_browser,
                &mut app.editor,
                &cmd_tx,
                files_height,
            );
        }
        ServerTab::Community => {
            community::show(ui, server, &cmd_tx);
        }
    }
}

/// Show only the file name when the Java path is long.
fn short_path(path: &str) -> String {
    let path = path.trim();
    if path.is_empty() {
        return "java".to_string();
    }
    if path.len() <= 18 {
        return path.to_string();
    }
    std::path::Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
        .to_string()
}

fn show_empty(ui: &mut egui::Ui, app: &mut AetherApp) {
    let mut open_create = false;
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.26).max(24.0));
        widgets::brand_mark(ui, 56.0);
        ui.add_space(14.0);
        ui.label(
            RichText::new("No server selected")
                .size(24.0)
                .strong()
                .color(theme::TEXT),
        );
        ui.add_space(6.0);
        ui.label(
            RichText::new("Create a new Paper server or manage one from the sidebar.")
                .color(theme::TEXT_DIM),
        );
        ui.add_space(18.0);
        if widgets::button(
            ui,
            "+  New Server",
            widgets::Kind::Primary,
            true,
            egui::vec2(150.0, 36.0),
        )
        .clicked()
        {
            open_create = true;
        }
    });
    if open_create {
        app.open_create_dialog();
    }
}
