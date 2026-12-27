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
    show_direct(ui, server, cmd_tx);
    ui.add_space(10.0);
    ui.separator();
    ui.add_space(6.0);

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

fn show_direct(
    ui: &mut egui::Ui,
    server: &mut ServerUi,
    cmd_tx: &tokio::sync::mpsc::UnboundedSender<UiCommand>,
) {
    ui.label(
        RichText::new("Direct connection (no tunnel)")
            .strong()
            .color(theme::TEXT),
    );
    ui.label(
        RichText::new("Optional UPnP mapping. Uses Minecraft Direct Connection; no registry or invitation code.")
            .small()
            .color(theme::TEXT_DIM),
    );
    ui.add_space(4.0);

    if server.status != ServerStatus::Online {
        ui.label(
            RichText::new("Start the server before enabling direct access.")
                .small()
                .color(theme::TEXT_DIM),
        );
        return;
    }

    if server.direct_loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Discovering the router and creating the mapping...");
            if ui.button("Cancel").clicked() {
                let _ = cmd_tx.send(UiCommand::StopDirect {
                    id: server.id.clone(),
                });
            }
        });
        return;
    }

    if let Some(address) = server.direct_address.clone() {
        ui.label(
            RichText::new("In Minecraft: Multiplayer → Direct Connection")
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
        ui.horizontal(|ui| {
            if ui.button("Copy address").clicked() {
                ui.ctx().copy_text(address);
            }
            if ui.button("Stop direct").clicked() {
                let _ = cmd_tx.send(UiCommand::StopDirect {
                    id: server.id.clone(),
                });
            }
        });
        return;
    }

    if let Some(error) = server.direct_error.clone() {
        ui.label(RichText::new(error).color(theme::LOG_ERROR));
        ui.add_space(4.0);
    }
    if ui
        .add_enabled(
            !server.direct_loading,
            egui::Button::new(if server.direct_error.is_some() {
                "Retry direct UPnP"
            } else {
                "Enable direct UPnP"
            }),
        )
        .clicked()
    {
        server.direct_loading = true;
        server.direct_error = None;
        let _ = cmd_tx.send(UiCommand::StartDirect {
            id: server.id.clone(),
            port: server.config.port,
        });
    }
    ui.label(
        RichText::new("Requires router UPnP. CG-NAT or firewall restrictions can block it. Keep online-mode and whitelist enabled.")
            .small()
            .color(theme::TEXT_DIM),
    );
}
