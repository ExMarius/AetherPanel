//! Main area for the selected server: header, Start / Restart / Stop / Kill
//! buttons, live RAM/CPU cards and the console.

use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};

use crate::{
    app::{AetherApp, ServerTab},
    models::{ServerStatus, UiCommand},
    ui::{console, files, theme},
};

pub fn show(ui: &mut egui::Ui, app: &mut AetherApp) {
    // A friend's server opened from the sidebar takes the whole main area,
    // exactly like a local server.
    if let Some((host, server_id)) = app.selected_remote.clone() {
        app.friend_guide = false;
        egui::ScrollArea::vertical().show(ui, |ui| {
            crate::ui::remote_access::show_remote_server(
                ui,
                &host,
                &server_id,
                &mut app.remote_command,
                &mut app.remote_last_poll,
            );
        });
        return;
    }

    if app.remote_page {
        egui::ScrollArea::vertical().show(ui, |ui| {
            let servers: Vec<(String, String)> = app
                .servers
                .iter()
                .map(|server| (server.id.clone(), server.config.name.clone()))
                .collect();
            crate::ui::remote_access::show(ui, &servers);
        });
        return;
    }

    let Some(index) = app
        .servers
        .iter()
        .position(|server| app.selected.as_deref() == Some(server.id.as_str()))
    else {
        show_empty(ui, app);
        return;
    };
    app.friend_guide = false;

    let cmd_tx = app.cmd_tx.clone();
    let server = &mut app.servers[index];
    let status = server.status;

    // ---- fixed header, identical on every tab (Pterodactyl-style):
    // name + status on the left, the power buttons on the right, on one level.
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_max_width((ui.available_width() - 470.0).max(220.0));
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(&server.config.name)
                            .size(22.0)
                            .strong()
                            .color(theme::TEXT),
                    )
                    .truncate(),
                );
                theme::status_badge(ui, status);
            });
            let subtitle = format!(
                "{} · {} MB RAM · port {} · {}",
                server.config.server_type.label(),
                server.config.ram_mb,
                server.config.port,
                server.dir.display()
            );
            ui.add(
                egui::Label::new(RichText::new(subtitle.clone()).small().color(theme::TEXT_FAINT))
                    .truncate(),
            )
            .on_hover_text(subtitle);
        });

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if action_button(ui, "Forțează oprirea", theme::RED, status.is_running()) {
                let _ = cmd_tx.send(UiCommand::Kill {
                    id: server.id.clone(),
                });
            }
            if action_button(
                ui,
                "Oprește",
                theme::ACCENT,
                matches!(status, ServerStatus::Starting | ServerStatus::Online),
            ) {
                let _ = cmd_tx.send(UiCommand::Stop {
                    id: server.id.clone(),
                });
            }
            if action_button(ui, "Repornește", theme::AMBER, status.is_running()) {
                let _ = cmd_tx.send(UiCommand::Restart {
                    id: server.id.clone(),
                    dir: server.dir.clone(),
                    config: server.config.clone(),
                });
            }
            if action_button(ui, "Pornește", theme::GREEN, status == ServerStatus::Offline) {
                let _ = cmd_tx.send(UiCommand::Start {
                    id: server.id.clone(),
                    dir: server.dir.clone(),
                    config: server.config.clone(),
                });
            }
        });
    });

    ui.add_space(8.0);

    // The redstone thread of this server: where it is listed and its players.
    let short_name: String = server.config.name.chars().take(28).collect();
    let list_label = if server.config.community_publish {
        "Publică"
    } else {
        "Privată"
    };
    theme::fir(ui, &short_name, list_label, "—", status == ServerStatus::Online);

    ui.add_space(8.0);

    // ---- server tabs: always directly under the header, on every page ----
    server_nav(ui, &mut server.tab);
    ui.add_space(10.0);

    // Live resource cards under the tabs. The console page shows these
    // values in its own, wider row, so every tab starts at the same level.
    if server.tab != ServerTab::Console {
        // ---- live resource cards ----
        let used_mb = if status.is_running() {
            server.ram_bytes as f64 / 1_048_576.0
        } else {
            0.0
        };
        let allocated_mb = server.config.ram_mb.max(1) as f64;
        let memory_text = if status.is_running() {
            format!("{} / {} MB", ro_number(used_mb), server.config.ram_mb)
        } else {
            format!("— / {} MB", server.config.ram_mb)
        };
        let cpu_text = if status.is_running() {
            format!("{}%", ro_number(server.cpu_percent as f64))
        } else {
            "—".to_string()
        };

        ui.horizontal(|ui| {
            stat_card(
                ui,
                "Memorie",
                &memory_text,
                if status.is_running() {
                    Some((used_mb / allocated_mb).clamp(0.0, 1.0) as f32)
                } else {
                    None
                },
                theme::ACCENT,
            );
            stat_card(
                ui,
                "Procesor",
                &cpu_text,
                if status.is_running() {
                    Some((server.cpu_percent / 100.0).clamp(0.0, 1.0))
                } else {
                    None
                },
                theme::GREEN,
            );
            stat_card(
                ui,
                "Java",
                &server.config.java_path,
                None,
                theme::TEXT_FAINT,
            );
        });
        ui.add_space(12.0);
    }

    match server.tab {
        ServerTab::Console => {
            console::page(ui, server, &cmd_tx);
        }
        ServerTab::Files => {
            files::show(ui, server, &mut app.file_browser, &mut app.editor, &cmd_tx);
        }
        ServerTab::Users => {
            crate::ui::remote_access::show_server_users(ui, &server.id, &server.config.name);
        }
        ServerTab::Players => {
            crate::ui::players::show(ui, server, &cmd_tx);
        }
        ServerTab::Backups => {
            crate::ui::server_pages::backups(ui, server, &cmd_tx);
        }
        ServerTab::Startup => {
            crate::ui::server_pages::startup(ui, server, &cmd_tx);
        }
        ServerTab::Settings => {
            crate::ui::server_pages::settings(ui, server, &cmd_tx);
        }
        ServerTab::Activity => {
            crate::ui::server_pages::activity(ui, server);
        }
        ServerTab::Community => {
            crate::ui::community::show(
                ui,
                server,
                &cmd_tx,
                &mut app.ddns_token_text,
                &mut app.ddns_domains_text,
                &mut app.ddns_status,
                &mut app.cf_token_text,
                &mut app.cf_zone_text,
                &mut app.cf_domain_text,
                &mut app.relay_host_text,
                &mut app.relay_token_text,
                &mut app.relay_tunnel_text,
                &mut app.relay_public_text,
                &mut app.playit_secret_text,
                &mut app.playit_address_text,
                &mut app.tunnel_enabled,
                &mut app.tunnel_relays_text,
                &mut app.app_config,
                &app.paths.config_file,
            );
        }
    }
}

/// Pages of one server, in the order of the menu. Only pages that exist are listed.
const SERVER_PAGES: [(ServerTab, &str); 9] = [
    (ServerTab::Console, "Consolă"),
    (ServerTab::Files, "Fișiere"),
    (ServerTab::Users, "Utilizatori"),
    (ServerTab::Players, "Jucători"),
    (ServerTab::Backups, "Backup-uri"),
    (ServerTab::Startup, "Pornire"),
    (ServerTab::Settings, "Setări"),
    (ServerTab::Activity, "Activitate"),
    (ServerTab::Community, "Comunitate"),
];

fn server_nav(ui: &mut egui::Ui, current: &mut ServerTab) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        for (tab, label) in SERVER_PAGES {
            let selected = *current == tab;
            let response = ui.selectable_value(current, tab, RichText::new(label).strong().color(
                if selected { theme::TEXT } else { theme::TEXT_DIM },
            ));
            if selected {
                let rect = response.rect;
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom() + 2.0,
                    Stroke::new(2.0, theme::ACCENT),
                );
            }
        }
    });
    ui.add(egui::Separator::default().spacing(4.0));
}

fn show_empty(ui: &mut egui::Ui, app: &mut AetherApp) {
    if app.friend_guide {
        match crate::ui::remote_access::show_friend_guide(ui) {
            crate::ui::remote_access::GuideAction::Stay => {}
            crate::ui::remote_access::GuideAction::Back => app.friend_guide = false,
            crate::ui::remote_access::GuideAction::Open(host) => {
                app.friend_guide = false;
                match crate::remote_access::view(&host).servers.first() {
                    Some(info) => {
                        app.selected_remote = Some((host, info.id.clone()));
                        app.selected = None;
                        app.remote_command.clear();
                        app.remote_last_poll = None;
                        app.remote_page = false;
                    }
                    None => app.remote_page = true,
                }
            }
        }
        return;
    }

    let mut open_create = false;
    let mut open_guide = false;
    let user_name = {
        let typed = app.login.name.trim().to_string();
        if typed.is_empty() {
            crate::ui::login::current_name()
        } else {
            typed
        }
    };
    let title_size = if ui.available_width() > 1100.0 { 30.0 } else { 26.0 };
    let card_width = (ui.available_width() - 64.0).clamp(240.0, 580.0);

    theme::empty_card(ui, card_width, |ui| {
        ui.vertical_centered(|ui| {
            theme::logo(ui, 52.0);
            ui.add_space(14.0);
            ui.label(
                RichText::new("Bun venit în AetherPanel")
                    .size(title_size)
                    .strong()
                    .color(theme::TEXT),
            );
            ui.add_space(10.0);
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Pornește servere Minecraft și dă-le prietenilor acces direct, \
fără port forwarding și fără parolă. Totul rămâne pe calculatorul tău.",
                    )
                    .color(theme::TEXT_DIM),
                )
                .wrap(),
            );
            ui.add_space(26.0);

            // Three short steps joined by the redstone wire, as in the mockup.
            let total = ui.available_width();
            let wire = ((total - 378.0) / 2.0).clamp(16.0, 120.0);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                start_step(ui, "1 · Numele tău");
                step_wire(ui, wire);
                start_step(ui, "2 · Primul server");
                step_wire(ui, wire);
                start_step(ui, "3 · Invită prietenii");
            });

            ui.add_space(24.0);
            ui.horizontal(|ui| {
                if theme::primary_button(
                    ui,
                    RichText::new("+  Creează primul server").strong(),
                    egui::vec2(250.0, 46.0),
                ) {
                    open_create = true;
                }
                if theme::secondary_button(
                    ui,
                    RichText::new("Intră la un prieten").strong(),
                    egui::vec2(220.0, 46.0),
                ) {
                    open_guide = true;
                }
            });

            ui.add_space(22.0);
            ui.separator();
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if !user_name.is_empty() {
                    theme::chip(ui, &format!("Nume: {user_name}"), true);
                }
                ui.label(RichText::new("Online-mode activ").size(10.5).color(theme::TEXT_FAINT));
                ui.label(RichText::new("·").size(10.5).color(theme::TEXT_FAINT));
                ui.label(RichText::new("Fără port forwarding").size(10.5).color(theme::TEXT_FAINT));
                ui.label(RichText::new("·").size(10.5).color(theme::TEXT_FAINT));
                ui.label(RichText::new("Fără cont sau parolă").size(10.5).color(theme::TEXT_FAINT));
            });

            // Hosts open right now: reachable with no server of your own.
            ui.add_space(18.0);
            ui.label(
                RichText::new("Panouri deschise acum")
                    .strong()
                    .color(theme::TEXT),
            );
            ui.label(
                RichText::new("Le poți adăuga ca gazdă fără să ai un server al tău. Îți trebuie doar panoul deschis.")
                    .small()
                    .color(theme::TEXT_DIM),
            );
            egui::ScrollArea::vertical()
                .max_height(190.0)
                .show(ui, |ui| {
                    crate::ui::community::show_host_discovery(ui);
                });
        });
    });

    if open_create {
        app.open_create_dialog();
    }
    if open_guide {
        app.friend_guide = true;
    }
}

/// One numbered step of the start card: a glowing redstone square over its label.
fn start_step(ui: &mut egui::Ui, label: &str) {
    ui.vertical(|ui| {
        ui.set_width(126.0);
        ui.vertical_centered(|ui| {
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(11.0, 11.0), egui::Sense::hover());
            let painter = ui.painter();
            painter.circle_filled(
                rect.center(),
                9.0,
                Color32::from_rgba_unmultiplied(229, 56, 59, 45),
            );
            painter.rect_filled(rect.shrink(1.0), CornerRadius::same(1), theme::RED_HI);
            ui.add_space(7.0);
            ui.label(RichText::new(label).size(10.5).strong().color(theme::TEXT));
        });
    });
}

/// The glowing wire stretch between two start steps.
fn step_wire(ui: &mut egui::Ui, width: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 11.0), egui::Sense::hover());
    let y = rect.center().y;
    let painter = ui.painter();
    painter.line_segment(
        [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
        Stroke::new(4.0, Color32::from_rgba_unmultiplied(229, 56, 59, 35)),
    );
    painter.line_segment(
        [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
        Stroke::new(1.8, theme::RED_HI),
    );
}

/// One-decimal number with the Romanian comma, e.g. `18,4`.
fn ro_number(value: f64) -> String {
    format!("{value:.1}").replace('.', ",")
}

fn action_button(ui: &mut egui::Ui, label: &str, color: Color32, enabled: bool) -> bool {
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).strong().color(Color32::WHITE))
            .fill(color.gamma_multiply(if enabled { 0.85 } else { 1.0 }))
            .min_size(egui::vec2(76.0, 32.0)),
    )
    .clicked()
}

fn stat_card(ui: &mut egui::Ui, title: &str, value: &str, fraction: Option<f32>, color: Color32) {
    theme::card_frame().show(ui, |ui| {
        ui.set_width(190.0);
        ui.set_min_height(56.0);
        ui.label(
            RichText::new(title)
                .small()
                .strong()
                .color(theme::TEXT_FAINT),
        );
        ui.add(
            egui::Label::new(RichText::new(value).monospace().color(theme::TEXT)).truncate(),
        );
        match fraction {
            Some(fraction) => {
                ui.add_space(2.0);
                ui.add(
                    egui::ProgressBar::new(fraction)
                        .desired_height(6.0)
                        .fill(color),
                );
            }
            None => {
                ui.add_space(8.0);
            }
        }
    });
}
