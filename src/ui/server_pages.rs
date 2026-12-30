//! Backups, Startup and Activity tabs of one server.

use eframe::egui::{self, RichText};

use crate::{app::ServerUi, ui::theme};

/// Backups are not implemented yet: archiving needs a zip dependency.
pub fn backups(ui: &mut egui::Ui) {
    ui.label(RichText::new("Backups").size(18.0).strong().color(theme::TEXT));
    ui.add_space(6.0);
    ui.label(
        RichText::new("Backups are not available yet. They need zip support, which comes in a later step.")
            .small()
            .color(theme::TEXT_DIM),
    );
}

/// Startup settings of the server, read from server.toml (editing comes later).
pub fn startup(ui: &mut egui::Ui, server: &ServerUi) {
    let config = &server.config;
    ui.label(RichText::new("Startup").size(18.0).strong().color(theme::TEXT));
    ui.add_space(6.0);
    egui::Grid::new("startup_grid").num_columns(2).spacing([24.0, 8.0]).show(ui, |ui| {
        row(ui, "Java", &config.java_path);
        row(ui, "Memory", &format!("{} MB", config.ram_mb));
        row(ui, "Server JAR", &config.jar_file);
        row(ui, "Port", &config.port.to_string());
        row(ui, "Aikar flags", if config.aikar_flags { "on" } else { "off" });
        row(ui, "Extra arguments", &config.extra_args.join(" "));
        row(ui, "Server type", &format!("{:?}", config.server_type));
    });
    ui.add_space(8.0);
    ui.label(
        RichText::new("These values come from server.toml in the server folder.")
            .small()
            .color(theme::TEXT_FAINT),
    );
}

/// Recent events of the server, newest first.
pub fn activity(ui: &mut egui::Ui, server: &ServerUi) {
    ui.label(RichText::new("Activity").size(18.0).strong().color(theme::TEXT));
    ui.add_space(6.0);
    if server.activity.is_empty() {
        ui.label(RichText::new("No activity yet.").small().color(theme::TEXT_FAINT));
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
