//! Community prototype: publish a server or create a Tailcat invitation.

use eframe::egui::{self, RichText};

use crate::{app::ServerUi, models::UiCommand, ui::theme};

pub fn show(
    ui: &mut egui::Ui,
    server: &mut ServerUi,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<UiCommand>,
    registry_mode: bool,
) {
    ui.label(
        RichText::new("Community prototype")
            .size(18.0)
            .strong()
            .color(theme::TEXT),
    );
    ui.add_space(4.0);
    let description = if registry_mode {
        "Community registry: online servers are published automatically. Tailcat is loaded from the complete package."
    } else {
        "Panel -> invitation -> mod -> player. Tailcat is loaded automatically from the complete package."
    };
    ui.label(RichText::new(description).small().color(theme::TEXT_DIM));
    ui.add_space(8.0);

    let server_ready = server.status.accepts_commands();
    if !server_ready {
        let message = if registry_mode {
            "Start the server to publish it to the community."
        } else {
            "Pornește serverul din butonul Start înainte de a crea invitația."
        };
        ui.label(RichText::new(message).small().color(theme::TEXT_DIM));
        ui.add_space(6.0);
    }

    let button_text = if registry_mode {
        "Publish to community"
    } else {
        "Create player invitation"
    };
    if ui
        .add_enabled(
            server_ready && !server.community_loading && server.community_invite.is_none(),
            egui::Button::new(button_text),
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
            let message = if registry_mode {
                "Starting Tailcat and publishing..."
            } else {
                "Starting Tailcat..."
            };
            ui.label(RichText::new(message).small().color(theme::TEXT_DIM));
        });
    }

    if let Some(address) = server.community_invite.clone() {
        ui.add_space(8.0);
        if registry_mode {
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
        } else {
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
    }

    if let Some(error) = server.community_error.clone() {
        ui.add_space(6.0);
        ui.label(RichText::new(error).color(theme::LOG_ERROR));
    }
}
