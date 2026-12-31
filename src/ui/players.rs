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

    theme::tab_toolbar(
        ui,
        "Jucători",
        if online {
            "Modificările sunt trimise serverului pornit, care le salvează în listele de mai jos."
        } else {
            "Pornește serverul ca să modifici jucători. Listele de mai jos sunt citite din folderul serverului."
        },
        |_| {},
    );
    if let Some(err) = &server.players.error {
        ui.label(RichText::new(err).small().color(theme::LOG_WARN));
        ui.add_space(6.0);
    }

    let name_id = ui.id().with("player_name");
    let mut name: String = ui.data_mut(|d| d.get_temp::<String>(name_id).unwrap_or_default());
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Numele jucătorului").color(theme::TEXT_DIM));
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
            RichText::new("3 până la 16 litere, cifre sau liniuță joasă (_).")
                .small()
                .color(theme::LOG_WARN),
        );
    }

    ui.horizontal_wrapped(|ui| {
        for kind in ListKind::ALL {
            let enabled = online && name_ok;
            if theme::small_secondary_button(ui, RichText::new(add_label_ro(kind)), enabled)
                .clicked()
            {
                commands.push(format!("{} {}", kind.add_command(), name.trim()));
            }
        }
    });
    ui.add_space(12.0);

    for kind in ListKind::ALL {
        let entries = server.players.get(kind);
        theme::section_label(ui, title_ro(kind), Some(entries.len()));
        ui.add_space(4.0);
        if entries.is_empty() {
            ui.label(
                RichText::new("Niciun jucător în listă.").small().color(theme::TEXT_FAINT),
            );
        }
        for entry in entries {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&entry.name).color(theme::TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::small_danger_button(ui, RichText::new("Elimină"), online).clicked()
                    {
                        commands.push(format!(
                            "{} {}",
                            kind.remove_command(),
                            entry.name
                        ));
                    }
                });
            });
        }
        ui.add_space(10.0);
    }

    for line in commands {
        let _ = cmd_tx.send(UiCommand::SendCommand {
            id: server.id.clone(),
            line,
        });
    }
}

/// Romanian titles of the three lists (display only; commands stay as they are).
fn title_ro(kind: ListKind) -> &'static str {
    match kind {
        ListKind::Ops => "Operatori",
        ListKind::Whitelist => "Listă albă",
        ListKind::Banned => "Jucători interziși",
    }
}

/// Romanian short labels for the add buttons.
fn add_label_ro(kind: ListKind) -> &'static str {
    match kind {
        ListKind::Ops => "+ Operator",
        ListKind::Whitelist => "+ Pe lista albă",
        ListKind::Banned => "+ Interzis",
    }
}
