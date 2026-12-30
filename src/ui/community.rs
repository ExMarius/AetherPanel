//! Community tab: public listing switch and servers announced by other installations.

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
        RichText::new("Public listing is off by default. Turn it on to show this server to other AetherPanel users.")
            .small()
            .color(theme::TEXT_DIM),
    );
    ui.add_space(8.0);
    show_friend_servers(ui);

    let mut publish = server.config.community_publish;
    if ui
        .checkbox(&mut publish, "List this server publicly for AetherPanel users")
        .changed()
    {
        server.config.community_publish = publish;
        let _ = cmd_tx.send(UiCommand::SetCommunityPublish {
            id: server.id.clone(),
            dir: server.dir.clone(),
            enabled: publish,
        });
    }
    ui.add_space(8.0);

    if server.status != ServerStatus::Online {
        ui.label(
            RichText::new("Start the server to list it publicly.")
                .small()
                .color(theme::TEXT_DIM),
        );
    }
}

/// Lists servers announced by other AetherPanel installations that are online now.
fn show_friend_servers(ui: &mut egui::Ui) {
    ui.label(
        RichText::new("Servers from other AetherPanel users")
            .strong()
            .color(theme::TEXT),
    );
    let servers = crate::remote_directory::online_servers();
    if servers.is_empty() {
        ui.label(
            RichText::new("No shared server is online right now. A closed panel disappears from this list.")
                .small()
                .color(theme::TEXT_DIM),
        );
    } else {
        for remote in servers {
            ui.label(RichText::new(remote.name.clone()).color(theme::TEXT));
        }
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_secs(5));
    ui.add_space(12.0);
}

