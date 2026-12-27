//! Community prototype: create and copy a Tailcat invitation from the panel.

use eframe::egui::{self, RichText};

use crate::{app::ServerUi, models::UiCommand, ui::theme};

pub fn show(
    ui: &mut egui::Ui,
    server: &mut ServerUi,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<UiCommand>,
) {
    ui.label(
        RichText::new("Community prototype")
            .size(18.0)
            .strong()
            .color(theme::TEXT),
    );
    ui.add_space(4.0);
    ui.label(
        RichText::new(
            "Panel -> invitation -> mod -> player. Requires tailcat in PATH; set AETHER_TAILCAT for a custom path.",
        )
        .small()
        .color(theme::TEXT_DIM),
    );
    ui.add_space(8.0);

    let server_ready = server.status.accepts_commands();
    if !server_ready {
        ui.label(
            RichText::new("Pornește serverul din butonul Start înainte de a crea invitația.")
                .small()
                .color(theme::TEXT_DIM),
        );
        ui.add_space(6.0);
    }

    if ui
        .add_enabled(
            server_ready && !server.community_loading && server.community_invite.is_none(),
            egui::Button::new("Create player invitation"),
        )
        .clicked()
    {
        server.community_loading = true;
        server.community_invite = None;
        server.community_error = None;
        let _ = cmd_tx.send(UiCommand::CreateCommunityInvite {
            id: server.id.clone(),
            port: server.config.port,
        });
    }

    if server.community_loading {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(
                RichText::new("Starting Tailcat...")
                    .small()
                    .color(theme::TEXT_DIM),
            );
        });
    }

    if let Some(address) = server.community_invite.clone() {
        ui.add_space(8.0);
        ui.label(
            RichText::new("Invitation for the mod:")
                .small()
                .color(theme::TEXT_DIM),
        );
        ui.add(
            egui::Label::new(
                RichText::new(address.clone())
                    .monospace()
                    .color(theme::TEXT),
            )
            .selectable(true),
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button("Copy invitation").clicked() {
                ui.ctx().copy_text(address.clone());
            }
            if ui.button("Stop invitation").clicked() {
                let _ = cmd_tx.send(UiCommand::StopCommunityInvite {
                    id: server.id.clone(),
                });
            }
        });
    }

    if let Some(error) = server.community_error.clone() {
        ui.add_space(6.0);
        ui.label(RichText::new(error).color(theme::LOG_ERROR));
    }
}
