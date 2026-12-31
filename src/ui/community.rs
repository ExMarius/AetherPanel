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
    theme::tab_toolbar(
        ui,
        "Comunitate",
        "Listarea publică este oprită implicit. Pornește-o ca să arăți acest server altor utilizatori AetherPanel.",
        |_| {},
    );
    show_friend_servers(ui);

    let mut publish = server.config.community_publish;
    if ui
        .checkbox(&mut publish, "Listează acest server public pentru utilizatorii AetherPanel")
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
            RichText::new("Pornește serverul ca să-l listezi public.")
                .small()
                .color(theme::TEXT_DIM),
        );
    }
}

/// Lists servers announced by other AetherPanel installations that are online now.
/// When an announcement carries the panel's remote-access key, the guest can
/// ask for access right here; the host approves it in its Utilizatori tab.
fn show_friend_servers(ui: &mut egui::Ui) {
    ui.label(
        RichText::new("Servere de la alți utilizatori AetherPanel")
            .strong()
            .color(theme::TEXT),
    );
    if let Some(code) = crate::remote_access::my_fingerprint() {
        ui.label(
            RichText::new(format!(
                "Codul panoului tău, de spus gazdei la verificare: {code}"
            ))
            .small()
            .color(theme::TEXT_DIM),
        );
    }
    let servers = crate::remote_directory::online_servers();
    if servers.is_empty() {
        ui.label(
            RichText::new("Niciun server partajat nu este online acum. Un panou închis dispare din listă.")
                .small()
                .color(theme::TEXT_DIM),
        );
    } else {
        let shared = crate::remote_access::shared_panels();
        let my_name = crate::ui::login::current_name();
        for remote in servers {
            ui.horizontal(|ui| {
                ui.label(RichText::new(remote.name.clone()).color(theme::TEXT));
                match &remote.host {
                    None => {
                        ui.label(
                            RichText::new("nu acceptă cereri de acces")
                                .small()
                                .color(theme::TEXT_DIM),
                        );
                    }
                    Some(host) => {
                        match shared.iter().find(|panel| &panel.host == host) {
                            None => {
                                if theme::small_primary_button(ui, RichText::new("Cere acces"), true)
                                    .clicked()
                                {
                                    crate::remote_access::request_access(
                                        host,
                                        &remote.name,
                                        &remote.name,
                                        &my_name,
                                    );
                                }
                            }
                            Some(panel) if panel.access_requested => {
                                ui.label(
                                    RichText::new("cerere trimisă · aștept aprobarea gazdei")
                                        .small()
                                        .color(theme::TEXT_DIM),
                                );
                                if theme::small_secondary_button(ui, RichText::new("Retrimite"), true)
                                    .clicked()
                                {
                                    crate::remote_access::request_access(
                                        host,
                                        &remote.name,
                                        &remote.name,
                                        &my_name,
                                    );
                                }
                            }
                            Some(_) => {
                                ui.label(
                                    RichText::new("panou adăugat")
                                        .small()
                                        .color(theme::TEXT_DIM),
                                );
                            }
                        }
                    }
                }
            });
        }
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_secs(5));
    ui.add_space(12.0);
}
