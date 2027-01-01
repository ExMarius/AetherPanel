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
    cf_token: &mut String,
    cf_zone: &mut String,
    cf_domain: &mut String,
    relay_host: &mut String,
    relay_token: &mut String,
    relay_tunnel: &mut String,
    relay_public: &mut String,
    playit_secret: &mut String,
    playit_address: &mut String,
    tunnel_enabled: &mut bool,
    tunnel_relays: &mut String,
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
    ui.label(
        RichText::new("— sau prin contul proprietarului comunității (Cloudflare): proprietarul creează tokenul o dată și îl dă membrilor în privat; fiecare membru completează doar subdomeniul lui mai sus și nu are nevoie de cont propriu.")
            .small()
            .color(theme::TEXT_DIM),
    );
    ui.horizontal(|ui| {
        ui.label(RichText::new("Token Cloudflare:").color(theme::TEXT));
        ui.add(egui::TextEdit::singleline(cf_token).desired_width(260.0));
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new("Zone ID:").color(theme::TEXT));
        ui.add(egui::TextEdit::singleline(cf_zone).desired_width(220.0));
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new("Domeniu zonă:").color(theme::TEXT));
        ui.add(egui::TextEdit::singleline(cf_domain).desired_width(200.0));
        ui.label(
            RichText::new("(ex. mc.exemplu.ro)")
                .small()
                .color(theme::TEXT_DIM),
        );
    });
    if theme::small_primary_button(ui, RichText::new("Salvează setările DDNS"), true).clicked() {
        let token = ddns_token.trim();
        let domains = ddns_domains.trim();
        let cft = cf_token.trim();
        let cfz = cf_zone.trim();
        let cfd = cf_domain.trim();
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
        app_config.cf_token = if cft.is_empty() {
            None
        } else {
            Some(cft.to_string())
        };
        app_config.cf_zone_id = if cfz.is_empty() {
            None
        } else {
            Some(cfz.to_string())
        };
        app_config.cf_domain = if cfd.is_empty() {
            None
        } else {
            Some(cfd.to_string())
        };
        match app_config.save(config_path) {
            Ok(()) => {
                *ddns_status = Some(
                    if token.is_empty()
                        && domains.is_empty()
                        && cft.is_empty()
                        && cfz.is_empty()
                        && cfd.is_empty()
                    {
                        "DDNS dezactivat (setările au fost șterse).".to_string()
                    } else if !cft.is_empty() || !cfz.is_empty() || !cfd.is_empty() {
                        if cft.is_empty()
                            || cfz.is_empty()
                            || cfd.is_empty()
                            || crate::ddns::subdomain_label(domains, cfd).is_none()
                        {
                            "Salvat, dar configurarea Cloudflare e incompletă sau subdomeniul e invalid (token + Zone ID + domeniu + subdomeniu sunt toate necesare)."
                                .to_string()
                        } else {
                            "Salvat. Panoul actualizează Cloudflare automat; confirmarea apare în consola serverului ([Community] DDNS actualizat)."
                                .to_string()
                        }
                    } else if crate::ddns::parse_domains(domains).is_empty() {
                        "Salvat, dar subdomeniul DuckDNS e invalid — verifică numele (doar litere, cifre, \"-\", \"_\")."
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
    ui.label(
        RichText::new("Relay static (VPS-ul proprietarului — înlocuiește e4mc cu o adresă fixă care nu se schimbă niciodată): proprietarul rulează relay-ul pe serverul lui o dată și dă fiecărui membru adresa relay-ului, portul de tunel, tokenul propriu și portul public propriu.")
            .small()
            .color(theme::TEXT_DIM),
    );
    ui.horizontal(|ui| {
        ui.label(RichText::new("Adresă relay:").color(theme::TEXT));
        ui.add(egui::TextEdit::singleline(relay_host).desired_width(220.0));
        ui.label(
            RichText::new("(IP sau domeniu al VPS-ului)")
                .small()
                .color(theme::TEXT_DIM),
        );
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new("Port tunel:").color(theme::TEXT));
        ui.add(egui::TextEdit::singleline(relay_tunnel).desired_width(70.0));
        ui.label(RichText::new("Port public (de la proprietar):").color(theme::TEXT));
        ui.add(egui::TextEdit::singleline(relay_public).desired_width(80.0));
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new("Token relay:").color(theme::TEXT));
        ui.add(egui::TextEdit::singleline(relay_token).desired_width(260.0));
    });
    if theme::small_primary_button(ui, RichText::new("Salvează setările relay"), true).clicked() {
        let host = relay_host.trim();
        let token = relay_token.trim();
        let tunnel_raw = relay_tunnel.trim();
        let public_raw = relay_public.trim();
        let tunnel_port: Option<u16> = if tunnel_raw.is_empty() {
            None
        } else {
            tunnel_raw.parse::<u16>().ok().filter(|port| *port != 0)
        };
        let public_port: Option<u16> = if public_raw.is_empty() {
            None
        } else {
            public_raw.parse::<u16>().ok().filter(|port| *port != 0)
        };
        if (!tunnel_raw.is_empty() && tunnel_port.is_none())
            || (!public_raw.is_empty() && public_port.is_none())
        {
            *ddns_status =
                Some("Salvarea a eșuat: porturile relay trebuie să fie numere între 1 și 65535.".to_string());
        } else {
            app_config.relay_host = if host.is_empty() {
                None
            } else {
                Some(host.to_string())
            };
            app_config.relay_token = if token.is_empty() {
                None
            } else {
                Some(token.to_string())
            };
            app_config.relay_tunnel_port = tunnel_port;
            app_config.relay_public_port = public_port;
            match app_config.save(config_path) {
                Ok(()) => {
                    *ddns_status = Some(
                        if host.is_empty() && token.is_empty() && public_port.is_none() {
                            "Relay static dezactivat (setările au fost șterse).".to_string()
                        } else if host.is_empty() || token.is_empty() || public_port.is_none() {
                            "Salvat, dar configurația relay e incompletă (adresă + token + port public sunt toate necesare)."
                                .to_string()
                        } else {
                            "Salvat. Panoul se conectează la relay automat; adresa fixă apare în adresele publicate ale serverului, etichetată \"static relay\"."
                                .to_string()
                        },
                    );
                }
                Err(err) => {
                    *ddns_status = Some(format!("Salvarea a eșuat: {err}"));
                }
            }
        }
    }
    ui.label(
        RichText::new("Playit.gg (adresă fixă gratuită, fără VPS și fără domeniu): creează cont gratuit pe playit.gg, un tunel TCP spre 127.0.0.1:<portul serverului>, apoi un agent și copiază cheia secretă (hex) a agentului. Panoul descarcă și pornește singur agentul oficial și publică adresa tunelului, care nu se schimbă niciodată. Limita gratuită: 4 tuneluri TCP per cont.")
            .small()
            .color(theme::TEXT_DIM),
    );
    ui.horizontal(|ui| {
        ui.label(RichText::new("Cheie secretă Playit:").color(theme::TEXT));
        ui.add(egui::TextEdit::singleline(playit_secret).desired_width(300.0));
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new("Adresă Playit manuală (opțional):").color(theme::TEXT));
        ui.add(egui::TextEdit::singleline(playit_address).desired_width(280.0));
        ui.label(
            RichText::new("(ex. nume.joinmc.link:12345 — doar dacă adresa nu e detectată automat)")
                .small()
                .color(theme::TEXT_DIM),
        );
    });
    if theme::small_primary_button(ui, RichText::new("Salvează setările Playit"), true).clicked() {
        let secret = playit_secret.trim();
        let address = playit_address.trim();
        if !address.is_empty() && !address.contains('.') {
            *ddns_status = Some(
                "Salvarea a eșuat: adresa Playit trebuie să arate ca nume.joinmc.link:12345."
                    .to_string(),
            );
        } else {
            app_config.playit_secret_key = if secret.is_empty() {
                None
            } else {
                Some(secret.to_string())
            };
            app_config.playit_address = if address.is_empty() {
                None
            } else {
                Some(address.to_string())
            };
            match app_config.save(config_path) {
                Ok(()) => {
                    *ddns_status = Some(
                        if secret.is_empty() && address.is_empty() {
                            "Playit dezactivat (setările au fost șterse).".to_string()
                        } else if address.is_empty() {
                            "Salvat. Panoul pornește agentul Playit singur; adresa fixă apare în adresele publicate ale serverului, etichetată \"playit relay\", la scurt timp după conectarea agentului."
                                .to_string()
                        } else {
                            "Salvat. Adresa Playit manuală e publicată permanent în adresele serverului, etichetată \"playit relay\"."
                                .to_string()
                        },
                    );
                }
                Err(err) => {
                    *ddns_status = Some(format!("Salvarea a eșuat: {err}"));
                }
            }
        }
    }
    ui.label(
        RichText::new("Tunnel gratuit AetherPanel (implicit pornit): panoul se conectează singur la relay-urile oficiale ale proiectului și primește o adresă fixă proprie, fără cont și fără configurare. Debifează dacă nu-l dorești.")
            .small()
            .color(theme::TEXT_DIM),
    );
    ui.checkbox(tunnel_enabled, RichText::new("Tunnel gratuit AetherPanel pornit").color(theme::TEXT));
    ui.horizontal(|ui| {
        ui.label(RichText::new("Relay-uri proprii (opțional, separate prin virgulă):").color(theme::TEXT));
        ui.add(egui::TextEdit::singleline(tunnel_relays).desired_width(340.0));
        ui.label(
            RichText::new("(host:port-tunel, ex. relay.domeniul-tău.ro:7000 — gol înseamnă relay-urile implicite)")
                .small()
                .color(theme::TEXT_DIM),
        );
    });
    if theme::small_primary_button(ui, RichText::new("Salvează setările tunnel"), true).clicked() {
        app_config.tunnel_enabled = Some(*tunnel_enabled);
        app_config.tunnel_relays = tunnel_relays
            .split(',')
            .map(|part| part.trim().to_string())
            .filter(|part| !part.is_empty())
            .collect();
        match app_config.save(config_path) {
            Ok(()) => {
                *ddns_status = Some(
                    if *tunnel_enabled {
                        "Salvat. Panoul se conectează singur la tunnelul gratuit; adresa fixă proprie apare în adresele publicate ale serverului, etichetată \"panel tunnel\"."
                            .to_string()
                    } else {
                        "Salvat. Tunnelul gratuit AetherPanel este dezactivat.".to_string()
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
