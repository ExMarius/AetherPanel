//! Players tab: operators, whitelist and banned players of one server.

use std::time::Duration;

use eframe::egui::{self, RichText};

use crate::{
    app::ServerUi,
    models::{ServerStatus, UiCommand},
    players::{self, ListKind, PlayerLists},
    ui::theme,
};

const REFRESH_EVERY: Duration = Duration::from_secs(2);

pub fn show(
    ui: &mut egui::Ui,
    server: &mut ServerUi,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<UiCommand>,
) {
    let due = server
        .players
        .loaded_at
        .is_none_or(|at| at.elapsed() >= REFRESH_EVERY);
    if due {
        server.players = PlayerLists::load(&server.dir);
    }
    ui.ctx().request_repaint_after(REFRESH_EVERY);

    let online = server.status == ServerStatus::Online;
    let mut commands: Vec<String> = Vec::new();

    ui.label(RichText::new("Players").size(18.0).strong().color(theme::TEXT));
    ui.label(
        RichText::new(if online {
            "Changes are sent to the running server, which saves them to the lists below."
        } else {
            "Start the server to change players. The lists below are read from the server folder."
        })
        .small()
        .color(theme::TEXT_DIM),
    );
    if let Some(err) = &server.players.error {
        ui.label(RichText::new(err).small().color(theme::LOG_WARN));
    }
    ui.add_space(8.0);

    let name_id = ui.id().with("player_name");
    let mut name: String = ui.data_mut(|d| d.get_temp::<String>(name_id).unwrap_or_default());
    ui.horizontal(|ui| {
        ui.label("Player name");
        ui.add(
            egui::TextEdit::singleline(&mut name)
                .desired_width(220.0)
                .hint_text("Steve_01"),
        );
    });
    ui.data_mut(|d| d.insert_temp(name_id, name.clone()));
    let name_ok = players::valid_name(name.trim());
    if !name.trim().is_empty() && !name_ok {
        ui.label(
            RichText::new("3 to 16 letters, digits or underscore.")
                .small()
                .color(theme::LOG_WARN),
        );
    }

    ui.horizontal(|ui| {
        for kind in ListKind::ALL {
            let enabled = online && name_ok;
            if ui
                .add_enabled(enabled, egui::Button::new(kind.add_label()))
                .clicked()
            {
                commands.push(format!("{} {}", kind.add_command(), name.trim()));
            }
        }
    });
    ui.add_space(12.0);

    let kinds = ListKind::ALL;
    ui.columns(kinds.len(), |columns| {
        for (column, kind) in columns.iter_mut().zip(kinds) {
            let entries = server.players.get(kind);
            theme::card_frame().show(column, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(132.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(kind.title()).strong().color(theme::TEXT));
                    ui.label(
                        RichText::new(entries.len().to_string())
                            .small()
                            .color(theme::TEXT_DIM),
                    );
                });
                ui.add_space(4.0);
                if entries.is_empty() {
                    ui.label(RichText::new("No players.").small().color(theme::TEXT_FAINT));
                }
                for entry in entries {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::Label::new(RichText::new(&entry.name).color(theme::TEXT))
                                .truncate(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_enabled(online, egui::Button::new(kind.remove_label()).small())
                                .clicked()
                            {
                                commands.push(format!("{} {}", kind.remove_command(), entry.name));
                            }
                        });
                    });
                }
            });
        }
    });

    for line in commands {
        let _ = cmd_tx.send(UiCommand::SendCommand {
            id: server.id.clone(),
            line,
        });
    }
}
