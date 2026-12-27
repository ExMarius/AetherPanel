//! Community prototype: automatic LAN discovery and optional shared registry.

use eframe::egui::{self, RichText};

use crate::{
    app::ServerUi,
    models::{ServerStatus, UiCommand},
    ui::theme,
};

pub fn show(
    ui: &mut egui::Ui,
    server: &mut ServerUi,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<UiCommand>,
) {
    ui.label(
        RichText::new("Community")
            .size(18.0)
            .strong()
            .color(theme::TEXT),
    );
    ui.add_space(4.0);
    ui.label(
        RichText::new("Community discovery is automatic. Online servers appear in the Minecraft mod.")
            .small()
            .color(theme::TEXT_DIM),
    );
    ui.add_space(8.0);

    if server.status != ServerStatus::Online {
        ui.label(
            RichText::new("Start the server; Tailcat and community discovery will start automatically.")
                .small()
                .color(theme::TEXT_DIM),
        );
        return;
    }

    if server.community_loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(
                RichText::new("Starting Tailcat and community discovery...")
                    .small()
                    .color(theme::TEXT_DIM),
            );
        });
        return;
    }

    if server.community_invite.is_some() {
        ui.label(
            RichText::new("Tailcat is running; this server is visible to community clients.")
                .small()
                .color(theme::TEXT_DIM),
        );
        return;
    }

    if let Some(error) = server.community_error.clone() {
        ui.label(RichText::new(error).color(theme::LOG_ERROR));
        ui.add_space(6.0);
        if ui.button("Retry").clicked() {
            server.community_loading = true;
            server.community_error = None;
            let _ = cmd_tx.send(UiCommand::CreateCommunityInvite {
                id: server.id.clone(),
                name: server.config.name.clone(),
                port: server.config.port,
            });
        }
        return;
    }

    ui.label(
        RichText::new("Starting community discovery...")
            .small()
            .color(theme::TEXT_DIM),
    );
}
