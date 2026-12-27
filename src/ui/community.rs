//! Community prototype: publish online servers to the shared registry.

use eframe::egui::{self, RichText};

use crate::{app::ServerUi, models::UiCommand, ui::theme};

pub fn show(
    ui: &mut egui::Ui,
    server: &mut ServerUi,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<UiCommand>,
    registry_configured: bool,
) {
    ui.label(
        RichText::new("Community")
            .size(18.0)
            .strong()
            .color(theme::TEXT),
    );
    ui.add_space(4.0);

    if !registry_configured {
        ui.label(
            RichText::new("Community registry is not configured.")
                .color(theme::LOG_ERROR),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new("Set AETHER_REGISTRY_URL to enable the online server list.")
                .small()
                .color(theme::TEXT_DIM),
        );
        return;
    }

    ui.label(
        RichText::new("Online servers are published automatically to the community registry.")
            .small()
            .color(theme::TEXT_DIM),
    );
    ui.add_space(8.0);

    let server_ready = server.status == crate::models::ServerStatus::Online;
    if !server_ready {
        ui.label(
            RichText::new("Start the server to publish it to the community.")
                .small()
                .color(theme::TEXT_DIM),
        );
        ui.add_space(6.0);
    }

    if ui
        .add_enabled(
            server_ready && !server.community_loading && server.community_invite.is_none(),
            egui::Button::new("Publish to community"),
        )
        .clicked()
    {
        server.community_auto_started = true;
        server.community_loading = true;
        server.community_invite = None;
        server.community_error = None;
        let _ = cmd_tx.send(UiCommand::CreateCommunityInvite {
            id: server.id.clone(),
            name: server.config.name.clone(),
            port: server.config.port,
        });
    }

    if server.community_loading {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(
                RichText::new("Starting Tailcat and publishing...")
                    .small()
                    .color(theme::TEXT_DIM),
            );
        });
    }

    if server.community_invite.is_some() {
        ui.add_space(8.0);
        ui.label(
            RichText::new("Tailcat is running; registry publication was requested.")
                .small()
                .color(theme::TEXT_DIM),
        );
        if ui.button("Stop publishing").clicked() {
            let _ = cmd_tx.send(UiCommand::StopCommunityInvite {
                id: server.id.clone(),
            });
        }
    }

    if let Some(error) = server.community_error.clone() {
        ui.add_space(6.0);
        ui.label(RichText::new(error).color(theme::LOG_ERROR));
    }
}
