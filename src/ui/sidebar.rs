//! Left sidebar: brand, "Server nou" button, the live server list,
//! bottom navigation and the signed-in user chip.

use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};

use crate::{
    app::{AetherApp, ServerTab, ServerUi},
    models::{ServerId, ServerStatus},
    ui::theme,
};

/// Romanian size with a comma, e.g. `1,84` instead of `1.84`; drops `,00`.
fn format_ro(value: f64) -> String {
    let text = format!("{value:.2}").replace('.', ",");
    let text = text.trim_end_matches('0').trim_end_matches(',');
    if text.is_empty() || text == "-" {
        "0".to_string()
    } else {
        text.to_string()
    }
}

/// Second line of a server row, exactly as in the approved mockup:
/// running servers show used memory, stopped ones show the server type.
fn server_meta(server: &ServerUi) -> String {
    let status = theme::status_label_ro(server.status);
    if server.status == ServerStatus::Offline {
        let kind = server.config.server_type.label();
        match &server.config.mc_version {
            Some(version) if !version.trim().is_empty() => {
                format!("{status} · {kind} {}", version.trim())
            }
            _ => format!("{status} · {kind}"),
        }
    } else {
        let used_gb = server.ram_bytes as f64 / 1_073_741_824.0;
        let total_gb = server.config.ram_mb as f64 / 1024.0;
        format!("{status} · {} / {} GB", format_ro(used_gb), format_ro(total_gb))
    }
}

/// Romanian label for a friend server's status, as reported by its panel.
fn remote_status_ro(status: &str) -> &'static str {
    match status {
        "Online" => "Online",
        "Starting" => "Pornire",
        "Stopping" => "Se oprește",
        _ => "Oprit",
    }
}

fn remote_status_enum(status: &str) -> ServerStatus {
    match status {
        "Online" => ServerStatus::Online,
        "Starting" => ServerStatus::Starting,
        "Stopping" => ServerStatus::Stopping,
        _ => ServerStatus::Offline,
    }
}

/// One full-width row of the bottom navigation. Returns true when clicked.
fn nav_item(
    ui: &mut egui::Ui,
    text: &str,
    on: bool,
    enabled: bool,
    hover: Option<&str>,
) -> bool {
    let fill = if on {
        Color32::from_rgba_unmultiplied(229, 56, 59, 36)
    } else {
        Color32::TRANSPARENT
    };
    let color = if on {
        theme::RED_HI
    } else if enabled {
        theme::TEXT_DIM
    } else {
        theme::TEXT_FAINT
    };
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let response = egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(text).strong().color(color)).truncate());
        })
        .response
        .interact(sense);
    let response = match hover {
        Some(text) => response.on_hover_text(text),
        None => response,
    };
    response.clicked()
}

pub fn show(ui: &mut egui::Ui, app: &mut AetherApp) {
    // ---- brand: logo mark, name and one-line promise ----
    ui.horizontal(|ui| {
        theme::logo(ui, 34.0);
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(RichText::new("Aether").size(17.0).strong().color(theme::TEXT));
                ui.label(RichText::new("Panel").size(17.0).strong().color(theme::RED_HI));
            });
            ui.label(
                RichText::new("Servere Minecraft, simplu")
                    .size(10.5)
                    .color(theme::TEXT_FAINT),
            );
        });
    });
    ui.add_space(12.0);

    // ---- primary action ----
    let can_create = app.creating.is_none();
    if ui
        .add_enabled(
            can_create,
            egui::Button::new(
                RichText::new("+  Server nou")
                    .strong()
                    .color(Color32::WHITE),
            )
            .fill(theme::ACCENT)
            .min_size(egui::vec2(ui.available_width(), 38.0)),
        )
        .clicked()
    {
        app.open_create_dialog();
    }

    // ---- auto-updater banner (kept from the previous menu) ----
    if let Some(info) = app.update_available.clone() {
        ui.add_space(8.0);
        if ui
            .add(
                egui::Button::new(
                    RichText::new(format!("Update disponibil (v{})", info.version))
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(theme::AMBER)
                .min_size(egui::vec2(ui.available_width(), 30.0)),
            )
            .on_hover_text("Descarcă versiunea nouă și repornește AetherPanel")
            .clicked()
        {
            app.update_confirm = true;
        }
        if let Some(error) = app.update_error.clone() {
            ui.add(egui::Label::new(RichText::new(error).small().color(theme::LOG_ERROR)).wrap());
        }
    }

    ui.add_space(12.0);
    theme::section_label(ui, "Serverele mele", Some(app.servers.len()));
    ui.add_space(6.0);

    let mut clicked: Option<ServerId> = None;
    let mut clicked_remote: Option<(String, String)> = None;
    let mut clicked_announced: Option<String> = None;

    // Reserve room for the bottom navigation and the user chip, so the
    // server list scrolls instead of pushing them off the screen.
    let list_height = (ui.available_height() - 156.0).max(70.0);
    egui::ScrollArea::vertical()
        .id_salt("sidebar_servers")
        .auto_shrink([false, false])
        .max_height(list_height)
        .show(ui, |ui| {
            if app.servers.is_empty() {
                egui::Frame::new()
                    .stroke(Stroke::new(1.0, theme::BORDER))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(12, 16))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new("Niciun server încă.\nApasă „Server nou” ca să începi.")
                                    .small()
                                    .color(theme::TEXT_FAINT),
                            );
                        });
                    });
            }

            for server in &app.servers {
                let selected = app.selected.as_deref() == Some(server.id.as_str());
                let fill = if selected {
                    Color32::from_rgba_unmultiplied(229, 56, 59, 48)
                } else {
                    Color32::from_rgba_unmultiplied(255, 255, 255, 5)
                };
                let stroke = if selected {
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(229, 56, 59, 128))
                } else {
                    Stroke::NONE
                };
                let meta = server_meta(server);
                let dot_color = theme::status_color(server.status);

                let response = egui::Frame::new()
                    .fill(fill)
                    .stroke(stroke)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(11, 9))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.with_layout(
                            egui::Layout::left_to_right(egui::Align::Min),
                            |ui| {
                                // Left accent bar; a transparent spacer of the
                                // same width keeps every row aligned.
                                let (bar, _) = ui.allocate_exact_size(
                                    egui::vec2(3.0, 34.0),
                                    egui::Sense::hover(),
                                );
                                if selected {
                                    ui.painter().rect_filled(
                                        bar,
                                        CornerRadius::same(1),
                                        theme::RED_HI,
                                    );
                                }
                                // Status dot, aligned with the name line.
                                let (dot_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(9.0, 17.0),
                                    egui::Sense::hover(),
                                );
                                let center = dot_rect.center();
                                if server.status != ServerStatus::Offline {
                                    ui.painter().circle_filled(
                                        center,
                                        7.0,
                                        Color32::from_rgba_unmultiplied(
                                            dot_color.r(),
                                            dot_color.g(),
                                            dot_color.b(),
                                            45,
                                        ),
                                    );
                                }
                                ui.painter().circle_filled(center, 4.0, dot_color);

                                ui.vertical(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&server.config.name)
                                                .strong()
                                                .color(theme::TEXT),
                                        )
                                        .truncate(),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(meta).size(10.5).color(theme::TEXT_DIM),
                                        )
                                        .truncate(),
                                    );
                                });
                            },
                        );
                    })
                    .response
                    .interact(egui::Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);

                if response.clicked() {
                    clicked = Some(server.id.clone());
                }

                ui.add_space(6.0);
            }

            // Servers on friends' panels, right under your own, so they can
            // be opened and controlled exactly like local ones. Servers the
            // host announced but we have no access to yet are listed too
            // (greyed), so it is obvious what to ask the host for.
            let mut remote_entries: Vec<(String, String, String, String, bool)> = Vec::new();
            let mut announced_entries: Vec<(String, String, String)> = Vec::new();
            let shared = crate::remote_access::shared_panels();
            let directory = crate::remote_directory::online_servers();
            for panel in &shared {
                let view = crate::remote_access::view(&panel.host);
                let fresh = view
                    .last_ok
                    .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(30));
                for server in &view.servers {
                    remote_entries.push((
                        panel.host.clone(),
                        server.id.clone(),
                        server.name.clone(),
                        server.status.clone(),
                        fresh,
                    ));
                }
                for entry in &directory {
                    if entry.host.as_deref() != Some(panel.host.as_str()) || entry.status.is_empty() {
                        continue;
                    }
                    let accessible = view.servers.iter().any(|server| server.name == entry.name);
                    let duplicate = announced_entries
                        .iter()
                        .any(|(host, name, _)| host == &panel.host && name == &entry.name);
                    if !accessible && !duplicate {
                        announced_entries.push((
                            panel.host.clone(),
                            entry.name.clone(),
                            entry.status.clone(),
                        ));
                    }
                }
            }
            if !remote_entries.is_empty() || !announced_entries.is_empty() {
                ui.add_space(4.0);
                theme::section_label(
                    ui,
                    "De la prieteni",
                    Some(remote_entries.len() + announced_entries.len()),
                );
                ui.add_space(6.0);
                for (host, id, name, status, fresh) in &remote_entries {
                    let selected = app
                        .selected_remote
                        .as_ref()
                        .is_some_and(|(picked_host, picked_id)| picked_host == host && picked_id == id);
                    let fill = if selected {
                        Color32::from_rgba_unmultiplied(229, 56, 59, 48)
                    } else {
                        Color32::from_rgba_unmultiplied(255, 255, 255, 5)
                    };
                    let stroke = if selected {
                        Stroke::new(1.0, Color32::from_rgba_unmultiplied(229, 56, 59, 128))
                    } else {
                        Stroke::NONE
                    };
                    let dot_color = if *fresh {
                        theme::status_color(remote_status_enum(status))
                    } else {
                        theme::TEXT_FAINT
                    };
                    let meta = if *fresh {
                        remote_status_ro(status).to_string()
                    } else {
                        "Nu răspunde acum".to_string()
                    };
                    let response = egui::Frame::new()
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(11, 9))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Min),
                                |ui| {
                                    let (bar, _) = ui.allocate_exact_size(
                                        egui::vec2(3.0, 34.0),
                                        egui::Sense::hover(),
                                    );
                                    if selected {
                                        ui.painter().rect_filled(
                                            bar,
                                            CornerRadius::same(1),
                                            theme::RED_HI,
                                        );
                                    }
                                    let (dot_rect, _) = ui.allocate_exact_size(
                                        egui::vec2(9.0, 17.0),
                                        egui::Sense::hover(),
                                    );
                                    let center = dot_rect.center();
                                    if *fresh && status != "Offline" {
                                        ui.painter().circle_filled(
                                            center,
                                            7.0,
                                            Color32::from_rgba_unmultiplied(
                                                dot_color.r(),
                                                dot_color.g(),
                                                dot_color.b(),
                                                45,
                                            ),
                                        );
                                    }
                                    ui.painter().circle_filled(center, 4.0, dot_color);
                                    ui.vertical(|ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(name.as_str())
                                                    .strong()
                                                    .color(theme::TEXT),
                                            )
                                            .truncate(),
                                        );
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(meta.as_str())
                                                    .size(10.5)
                                                    .color(theme::TEXT_DIM),
                                            )
                                            .truncate(),
                                        );
                                    });
                                },
                            );
                        })
                        .response
                        .interact(egui::Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if response.clicked() {
                        clicked_remote = Some((host.clone(), id.clone()));
                    }
                    ui.add_space(6.0);
                }
                for (host, name, status) in &announced_entries {
                    let dot_color = theme::status_color(remote_status_enum(status));
                    let meta = format!("{} · fără acces încă", remote_status_ro(status));
                    let response = egui::Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 5))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(11, 9))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Min),
                                |ui| {
                                    let (bar, _) = ui.allocate_exact_size(
                                        egui::vec2(3.0, 34.0),
                                        egui::Sense::hover(),
                                    );
                                    let _ = bar;
                                    let (dot_rect, _) = ui.allocate_exact_size(
                                        egui::vec2(9.0, 17.0),
                                        egui::Sense::hover(),
                                    );
                                    let center = dot_rect.center();
                                    ui.painter().circle_filled(center, 4.0, dot_color);
                                    ui.vertical(|ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(name.as_str())
                                                    .strong()
                                                    .color(theme::TEXT_DIM),
                                            )
                                            .truncate(),
                                        );
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(meta.as_str())
                                                    .size(10.5)
                                                    .color(theme::TEXT_FAINT),
                                            )
                                            .truncate(),
                                        );
                                    });
                                },
                            );
                        })
                        .response
                        .interact(egui::Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Gazda l-a anunțat, dar nu ți-a dat acces încă. Apasă ca să vezi codul tău de prieten și starea gazdei.");
                    if response.clicked() {
                        clicked_announced = Some(host.clone());
                    }
                    ui.add_space(6.0);
                }
            }
        });

    if let Some(id) = clicked {
        app.selected = Some(id);
        app.selected_remote = None;
        app.remote_command.clear();
        app.remote_last_poll = None;
        app.remote_page = false;
    }
    if let Some((host, id)) = clicked_remote {
        app.selected_remote = Some((host, id));
        app.selected = None;
        app.remote_command.clear();
        app.remote_last_poll = None;
        app.remote_page = false;
        app.friend_guide = false;
    }
    if let Some(host) = clicked_announced {
        crate::ui::remote_access::select_host(&host);
        app.remote_page = true;
        app.selected_remote = None;
        app.remote_command.clear();
        app.remote_last_poll = None;
    }

    // ---- bottom navigation ----
    ui.separator();
    ui.add_space(4.0);
    let selected_index = app
        .servers
        .iter()
        .position(|server| app.selected.as_deref() == Some(server.id.as_str()));
    let community_on = matches!(
        selected_index,
        Some(index)
            if !app.remote_page && app.servers[index].tab == ServerTab::Community
    );

    if nav_item(ui, "Acces prieteni", app.remote_page, true, None) {
        app.remote_page = true;
        app.selected_remote = None;
    }
    ui.add_space(3.0);
    // With a server selected this opens its Community tab; without one it
    // opens the friend guide, which has the same host discovery list.
    if nav_item(ui, "Comunitate", community_on, true, None) {
        app.selected_remote = None;
        match selected_index {
            Some(index) => {
                app.servers[index].tab = ServerTab::Community;
                app.remote_page = false;
            }
            None => {
                app.remote_page = false;
                app.friend_guide = true;
            }
        }
    }

    // ---- signed-in user chip ----
    ui.add_space(6.0);
    ui.separator();
    let user_name = {
        let typed = app.login.name.trim().to_string();
        if typed.is_empty() {
            crate::ui::login::current_name()
        } else {
            typed
        }
    };
    let initial: String = user_name
        .chars()
        .next()
        .map(|ch| ch.to_uppercase().collect())
        .unwrap_or_else(|| "A".to_string());

    ui.horizontal(|ui| {
        egui::Frame::new()
            .fill(theme::ACCENT)
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::symmetric(9, 6))
            .show(ui, |ui| {
                ui.label(RichText::new(initial).strong().color(Color32::WHITE));
            });
        // Logout pinned to the right edge, name next to the avatar.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new("Ieși").small().color(theme::TEXT_DIM))
                        .frame(false),
                )
                .on_hover_text("Deconectare")
                .clicked()
            {
                app.login.lock();
            }
        });
        ui.vertical(|ui| {
            ui.set_width(150.0);
            let name = if user_name.is_empty() { "Tu" } else { &user_name };
            ui.add(
                egui::Label::new(RichText::new(name).strong().color(theme::TEXT)).truncate(),
            );
            ui.add(
                egui::Label::new(
                    RichText::new("Gazdă · pe acest calculator")
                        .size(10.5)
                        .color(theme::TEXT_FAINT),
                )
                .truncate(),
            );
        });
    });
}
