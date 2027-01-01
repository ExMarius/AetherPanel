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
    ddns_token: &mut String,
    ddns_domains: &mut String,
    ddns_status: &mut Option<String>,
    app_config: &mut crate::config::AppConfig,
    config_path: &std::path::Path,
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

    // DDNS: stable DuckDNS hostname kept current by the panel itself
    // (persisted in config.toml; env vars still override when set).
    ui.label(
        RichText::new("Subdomeniu DDNS (DuckDNS) — adresă stabilă pentru jucători")
            .strong()
            .color(theme::TEXT),
    );
    ui.label(
        RichText::new("Cont gratuit pe duckdns.org (fără expirare, spre deosebire de No-IP): creează un subdomeniu, copiază tokenul aici. Panoul actualizează automat adresa publică (IPv6 + IPv4 mapat); jucătorii salvează numele o dată.")
            .small()
            .color(theme::TEXT_DIM),
    );
    ui.horizontal(|ui| {
        ui.label(RichText::new("Token DuckDNS:").color(theme::TEXT));
        ui.add(egui::TextEdit::singleline(ddns_token).desired_width(260.0));
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new("Subdomeniu:").color(theme::TEXT));
        ui.add(egui::TextEdit::singleline(ddns_domains).desired_width(180.0));
        ui.label(
            RichText::new(".duckdns.org")
                .small()
                .color(theme::TEXT_DIM),
        );
    });
    if theme::small_primary_button(ui, RichText::new("Salvează setările DDNS"), true).clicked() {
        let token = ddns_token.trim();
        let domains = ddns_domains.trim();
        app_config.ddns_token = if token.is_empty() {
            None
        } else {
            Some(token.to_string())
        };
        app_config.ddns_domains = if domains.is_empty() {
            None
        } else {
            Some(domains.to_string())
        };
        let parsed_ok = !domains.is_empty() && !crate::ddns::parse_domains(domains).is_empty();
        match app_config.save(config_path) {
            Ok(()) => {
                *ddns_status = Some(
                    if token.is_empty() && domains.is_empty() {
                        "DDNS dezactivat (setările au fost șterse).".to_string()
                    } else if !parsed_ok {
                        "Salvat, dar subdomeniul e invalid — verifică numele (doar litere, cifre, \"-\", \"_\")."
                            .to_string()
                    } else if token.is_empty() {
                        "Salvat, dar lipsește tokenul DuckDNS.".to_string()
                    } else {
                        "Salvat. Panoul actualizează DuckDNS automat; confirmarea apare în consola serverului ([Community] DDNS actualizat)."
                            .to_string()
                    },
                );
            }
            Err(err) => {
                *ddns_status = Some(format!("Salvarea a eșuat: {err}"));
            }
        }
    }
    if let Some(status) = ddns_status.as_deref() {
        ui.label(RichText::new(status).small().color(theme::TEXT_DIM));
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
/// Your own code is at the top (the one you offer); each listed panel can be
/// added as a host with one click, from the public key in its signed
/// announcement. The host still has to add you by your code before its
/// servers answer.
fn show_friend_servers(ui: &mut egui::Ui) {
    ui.label(
        RichText::new("Servere de la alți utilizatori AetherPanel")
            .strong()
            .color(theme::TEXT),
    );

    // Your code: offered to a host, who pastes it in Utilizatori.
    match crate::remote_access::my_friend_code() {
        Some(code) => {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Codul tău, de trimis gazdei:")
                        .small()
                        .color(theme::TEXT_DIM),
                );
                if theme::small_secondary_button(ui, RichText::new("Copiază codul"), true).clicked() {
                    ui.ctx().copy_text(code.clone());
                }
            });
            ui.add(
                egui::Label::new(RichText::new(code.as_str()).small().monospace())
                    .wrap_mode(egui::TextWrapMode::Extend),
            );
        }
        None => {
            ui.label(
                RichText::new("Accesul la distanță nu pornește acum.")
                    .small()
                    .color(theme::TEXT_DIM),
            );
        }
    }
    ui.label(
        RichText::new("Gazda te adaugă cu codul ăsta în fila Utilizatori a serverului ei.")
            .small()
            .color(theme::TEXT_DIM),
    );
    ui.add_space(8.0);
    show_host_discovery(ui);
}

/// Panels open right now (announced since the last few seconds), each ready
/// to be added as a host with one click. Used on server Community tabs, on
/// the global Acces page and in the friend guide, so a panel without any
/// server of its own can still reach discovery.
pub fn show_host_discovery(ui: &mut egui::Ui) {
    let servers = crate::remote_directory::online_servers();
    if servers.is_empty() {
        ui.label(
            RichText::new("Niciun panou deschis acum. Un panou închis dispare din listă după câteva secunde.")
                .small()
                .color(theme::TEXT_DIM),
        );
    } else {
        let shared = crate::remote_access::shared_panels();
        for remote in servers {
            ui.horizontal(|ui| {
                let label = if remote.status.is_empty() {
                    remote.name.clone()
                } else {
                    let status = match remote.status.as_str() {
                        "Online" => "Online",
                        "Offline" => "Oprit",
                        "Starting" => "Pornește",
                        other => other,
                    };
                    format!("{} · {status}", remote.name)
                };
                ui.label(RichText::new(label).color(theme::TEXT));
                match &remote.host {
                    None => {
                        ui.label(
                            RichText::new("nu poate fi adăugată direct încă")
                                .small()
                                .color(theme::TEXT_DIM),
                        );
                    }
                    Some(host) => {
                        if shared.iter().any(|panel| &panel.host == host) {
                            ui.label(
                                RichText::new("gazda e adăugată")
                                    .small()
                                    .color(theme::TEXT_DIM),
                            );
                        } else if theme::small_primary_button(ui, RichText::new("Adaugă gazda"), true)
                            .clicked()
                        {
                            let _ = crate::remote_access::add_host_by_key(&remote.name, host);
                        }
                    }
                }
            });
        }
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_secs(5));
    ui.add_space(12.0);
}
