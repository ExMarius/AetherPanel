//! Community prototype tab: automatic LAN discovery and the Tailcat
//! invitation for players on other networks.

use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};

use crate::{
    app::ServerUi,
    models::{ServerStatus, UiCommand},
    ui::{theme, widgets},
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
    ui.add_space(2.0);
    ui.label(
        RichText::new(
            "LAN servers are discovered automatically. For other networks, share the invitation below with trusted players.",
        )
        .small()
        .color(theme::TEXT_DIM),
    );
    ui.add_space(12.0);

    if server.status != ServerStatus::Online {
        theme::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter()
                    .circle_filled(rect.center(), 4.0, theme::TEXT_FAINT);
                ui.label(RichText::new("Server offline").strong().color(theme::TEXT));
            });
            ui.add_space(3.0);
            ui.label(
                RichText::new(
                    "Start the server. Tailcat and community discovery start automatically when it is online.",
                )
                .small()
                .color(theme::TEXT_DIM),
            );
        });
        return;
    }

    if server.community_loading {
        theme::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Starting Tailcat and community discovery...")
                        .small()
                        .color(theme::TEXT_DIM),
                );
            });
        });
        return;
    }

    if let Some(address) = server.community_invite.clone() {
        theme::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());

            ui.label(
                RichText::new("CROSS-NETWORK INVITATION")
                    .small()
                    .strong()
                    .color(theme::TEXT_FAINT),
            );
            ui.add_space(3.0);
            ui.label(
                RichText::new("Share this address with players outside your LAN.")
                    .small()
                    .color(theme::TEXT_DIM),
            );

            ui.add_space(8.0);
            egui::Frame::new()
                .fill(theme::BG_CONSOLE)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(10, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            RichText::new(address.clone())
                                .monospace()
                                .size(12.5)
                                .color(theme::TEXT),
                        )
                        .selectable(true)
                        .wrap_mode(egui::TextWrapMode::Wrap),
                    );
                });

            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                widgets::chip(
                    ui,
                    &format!("Minecraft port {}", server.config.port),
                    theme::ACCENT_HOVER,
                );
                widgets::chip(ui, "LAN discovery active", theme::GREEN);
            });

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if widgets::button(
                    ui,
                    "Copy invitation",
                    widgets::Kind::Primary,
                    true,
                    egui::vec2(136.0, 32.0),
                )
                .clicked()
                {
                    ui.ctx().copy_text(address.clone());
                }
                if widgets::button(
                    ui,
                    "Stop Tailcat",
                    widgets::Kind::Secondary,
                    true,
                    egui::vec2(112.0, 32.0),
                )
                .clicked()
                {
                    let _ = cmd_tx.send(UiCommand::StopCommunityInvite {
                        id: server.id.clone(),
                    });
                }
            });

            ui.add_space(8.0);
            ui.label(
                RichText::new(
                    "The invitation is a connection capability. Share it only with the intended player.",
                )
                .size(10.5)
                .color(theme::TEXT_FAINT),
            );
        });
        return;
    }

    if let Some(error) = server.community_error.clone() {
        egui::Frame::new()
            .fill(Color32::from_rgb(48, 20, 24))
            .stroke(Stroke::new(1.0, theme::RED.gamma_multiply(0.45)))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new("Community tunnel could not start")
                        .strong()
                        .color(theme::LOG_ERROR),
                );
                ui.add_space(3.0);
                ui.label(RichText::new(error).small().color(theme::TEXT_DIM));
                ui.add_space(9.0);
                if widgets::button(
                    ui,
                    "Retry",
                    widgets::Kind::Primary,
                    true,
                    egui::vec2(84.0, 30.0),
                )
                .clicked()
                {
                    server.community_loading = true;
                    server.community_error = None;
                    let _ = cmd_tx.send(UiCommand::CreateCommunityInvite {
                        id: server.id.clone(),
                        name: server.config.name.clone(),
                        port: server.config.port,
                    });
                }
            });
        return;
    }

    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            RichText::new("Starting community discovery...")
                .small()
                .color(theme::TEXT_DIM),
        );
    });
}
