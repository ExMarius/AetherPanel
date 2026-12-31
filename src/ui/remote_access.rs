//! Remote access section of the Community tab: share this panel with someone,
//! or open a panel that someone shared with you.

use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant},
};

use eframe::egui::{self, RichText};
use serde_json::json;

use crate::{
    models::ServerStatus,
    remote_access::{self, Grant, Guest, PERM_COUNT, Perm, View},
    ui::theme,
};

/// Server id -> checkboxes, in the order of `Perm::ALL`.
type Grid = BTreeMap<String, [bool; PERM_COUNT]>;

const POLL_EVERY: Duration = Duration::from_secs(3);

#[derive(Default)]
struct UiState {
    host_error: String,
    /// Tab of a friend's server page opened from the sidebar:
    /// 0 Console, 1 Files, 2 Players.
    remote_tab: u8,
    /// Server the remote page was last opened for; resets helpers on change.
    remote_server: String,
    /// Polls alternate between status and the active tab's data.
    poll_alt: bool,
    /// Console filter on a friend's server page.
    remote_filter: String,
    remote_warnings_only: bool,
    /// File the guest asked to open, and the text in the editor.
    file_wanted: Option<String>,
    file_buffer: String,
    file_buffer_rel: Option<String>,
    files_new: String,
    /// Row being renamed: (rel, new name).
    renaming: Option<(String, String)>,
    /// Row waiting for a second click to delete.
    delete_armed: Option<String>,
    users_name: String,
    users_code: String,
    /// Permissions ticked for a friend added on the Users tab, in the order of `Perm::ALL`.
    users_perms: [bool; PERM_COUNT],
    users_perms_loaded: bool,
    users_error: String,
    users_note: String,
    /// Guest being edited on the Users tab, with the grid for this server only.
    users_editing: Option<(String, Grid)>,
    my_name: String,
    my_name_loaded: bool,
    my_name_note: String,
}

impl UiState {
    fn reset_files(&mut self) {
        self.file_wanted = None;
        self.file_buffer.clear();
        self.file_buffer_rel = None;
        self.files_new.clear();
        self.renaming = None;
        self.delete_armed = None;
    }
}

static STATE: OnceLock<Mutex<UiState>> = OnceLock::new();

fn state() -> MutexGuard<'static, UiState> {
    STATE
        .get_or_init(|| Mutex::new(UiState::default()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `servers` are (id, name) of this panel's servers, used for the guest summary.
pub fn show(ui: &mut egui::Ui, servers: &[(String, String)]) {
    let mut guard = state();
    let s = &mut *guard;

    ui.label(RichText::new("Acces la distanță").strong().color(theme::TEXT));
    ui.label(
        RichText::new("Cel care vrea acces își trimite codul din panoul lui. Gazda îl lipește în fila Utilizatori a serverului și alege permisiunile. Mesajele trec prin relee Nostr publice și sunt criptate; gazda trebuie să fie deschisă și online.")
            .small()
            .color(theme::TEXT_DIM),
    );
    ui.add_space(10.0);

    // Your own code: this is the one you offer when you want access somewhere.
    ui.label(RichText::new("Codul tău de prieten").strong().color(theme::TEXT));
    ui.label(
        RichText::new("Trimite-l gazdei care trebuie să te adauge. Singur nu deschide nimic: fără aprobare în Utilizatori, cererile sunt refuzate.")
            .small()
            .color(theme::TEXT_DIM),
    );
    match remote_access::my_friend_code() {
        Some(code) => {
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(RichText::new(code.as_str()).small().monospace()).wrap());
                if ui.button("Copiază codul").clicked() {
                    ui.ctx().copy_text(code.clone());
                }
            });
        }
        None => {
            ui.label(
                RichText::new(format!(
                    "Accesul la distanță nu pornește: {}",
                    remote_access::init_error().unwrap_or_else(|| "motiv necunoscut".to_string())
                ))
                .small()
                .color(theme::RED),
            );
        }
    }
    ui.add_space(10.0);

    // Host discovery: works even when this panel has no server at all.
    ui.label(RichText::new("Adaugă o gazdă din Comunitate").strong().color(theme::TEXT));
    ui.label(
        RichText::new("Panouri deschise acum, chiar dacă serverele lor sunt oprite. Apasă „Adaugă gazda” pe panoul prietenului, apoi trimite-i codul tău de mai sus.")
            .small()
            .color(theme::TEXT_DIM),
    );
    crate::ui::community::show_host_discovery(ui);
    ui.add_space(10.0);

    // Panels shared with us: added from discovery above or from Community.
    ui.label(RichText::new("Panouri la care ai acces").strong().color(theme::TEXT));
    ui.label(
        RichText::new("Serverele gazdei apar în bara din stânga, la „De la prieteni” — de acolo le pornești, oprești și controlezi, ca pe serverele tale.")
            .small()
            .color(theme::TEXT_DIM),
    );
    let shared = remote_access::shared_panels();
    if shared.is_empty() {
        ui.label(
            RichText::new("Niciun panou încă.")
                .small()
                .color(theme::TEXT_DIM),
        );
    }
    for panel in shared {
        ui.horizontal(|ui| {
            let now = remote_access::view(&panel.host);
            let state_text = if now.last_ok.is_some() {
                "Conectat"
            } else if now.busy {
                "Aștept gazda"
            } else {
                "Nu răspunde încă"
            };
            ui.label(RichText::new(state_text).small().color(theme::TEXT_DIM));
            ui.label(RichText::new(panel.label.as_str()).color(theme::TEXT));
            if ui.small_button("Șterge").clicked() {
                match remote_access::remove_shared(&panel.host) {
                    Ok(()) => s.host_error.clear(),
                    Err(err) => s.host_error = format!("{err:#}"),
                }
            }
        });
    }
    ui.add_space(10.0);

    // Friends with access to this panel. Adding and editing permissions is
    // per server, in that server's Utilizatori tab; here they can be removed.
    ui.label(RichText::new("Cine are acces la panoul tău").strong().color(theme::TEXT));
    ui.label(
        RichText::new("Îi adaugi în fila Utilizatori a fiecărui server, după codul trimis de ei.")
            .small()
            .color(theme::TEXT_DIM),
    );
    let guests = remote_access::guests();
    if guests.is_empty() {
        ui.label(RichText::new("Nimeni încă.").small().color(theme::TEXT_DIM));
    }
    for guest in guests {
        ui.horizontal(|ui| {
            ui.label(RichText::new(guest.name.as_str()).color(theme::TEXT));
            let tag = if guest.friend_key.is_some() { "prieten" } else { "invitație veche" };
            ui.label(RichText::new(tag).small().color(theme::TEXT_DIM));
            if guest.friend_key.is_some() {
                let (text, color) = if guest.last_seen > 0 {
                    (
                        format!(
                            "Conectat · ultima cerere acum {}s",
                            remote_access::seconds_since(guest.last_seen)
                        ),
                        theme::TEXT,
                    )
                } else {
                    ("Aștept prietenul".to_string(), theme::TEXT_DIM)
                };
                ui.label(RichText::new(text).small().color(color));
            }
            ui.label(RichText::new(summary(&guest, servers)).small().color(theme::TEXT_DIM));
            if ui.small_button("Șterge accesul").clicked() {
                match remote_access::revoke(&guest.id) {
                    Ok(()) => s.host_error.clear(),
                    Err(err) => s.host_error = format!("{err:#}"),
                }
            }
        });
    }
    if !s.host_error.is_empty() {
        ui.label(RichText::new(&s.host_error).small().color(theme::RED));
    }
    ui.add_space(10.0);

    // Name of this panel's owner, shown on the host next to your code.
    if !s.my_name_loaded {
        s.my_name = crate::ui::login::current_name();
        s.my_name_loaded = true;
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new("Numele tău").color(theme::TEXT));
        ui.add(egui::TextEdit::singleline(&mut s.my_name).desired_width(160.0));
        if ui.button("Salvează numele").clicked() {
            match crate::ui::login::save_name(&s.my_name) {
                Ok(()) => s.my_name_note = "Nume salvat.".to_string(),
                Err(err) => s.my_name_note = format!("{err:#}"),
            }
        }
        if !s.my_name_note.is_empty() {
            ui.label(RichText::new(&s.my_name_note).small().color(theme::TEXT_DIM));
        }
    });
    ui.add_space(6.0);

    match remote_access::host_stats() {
        Some((relays, served, last)) => {
            let last = last.map_or_else(
                || "niciodată".to_string(),
                |secs| format!("acum {secs}s"),
            );
            ui.label(
                RichText::new(format!(
                    "Diagnostic · relee: {relays} · cereri răspunse: {served} · ultima cerere: {last}"
                ))
                .small()
                .color(theme::TEXT_DIM),
            );
        }
        None => {}
    }
    // Activity: who asked for what. Written by the host; no content, no secrets.
    ui.collapsing("Activitate (cine a făcut ce)", |ui| {
        let lines = remote_access::journal_lines(50);
        if lines.is_empty() {
            ui.label(RichText::new("Nimic încă.").small().color(theme::TEXT_DIM));
        }
        for line in lines.iter().rev() {
            if let Ok(entry) = serde_json::from_str::<serde_json::Value>(line) {
                let text = |key: &str| {
                    entry
                        .get(key)
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string()
                };
                let ok = entry.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
                ui.label(
                    RichText::new(format!(
                        "{} · {} · {} {} · {}",
                        entry.get("time").and_then(|v| v.as_u64()).unwrap_or(0),
                        text("friend"),
                        text("action"),
                        text("server"),
                        if ok {
                            "ok".to_string()
                        } else {
                            format!("refuzat: {}", text("reason"))
                        }
                    ))
                    .small()
                    .monospace()
                    .color(theme::TEXT_DIM),
                );
            }
        }
    });
}


/// Power button like on a local server page.
fn power_button(ui: &mut egui::Ui, label: &str, color: egui::Color32, enabled: bool) -> bool {
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).strong().color(egui::Color32::WHITE))
            .fill(color.gamma_multiply(if enabled { 0.85 } else { 1.0 }))
            .min_size(egui::vec2(76.0, 32.0)),
    )
    .clicked()
}

/// Tab row of a friend's server page, styled like the local server tabs.
fn remote_tabs(ui: &mut egui::Ui, current: &mut u8) {
    const TABS: [(u8, &str); 3] = [(0, "Consolă"), (1, "Fișiere"), (2, "Jucători")];
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        for (tab, label) in TABS {
            let selected = *current == tab;
            let response = ui.selectable_value(
                current,
                tab,
                RichText::new(label)
                    .strong()
                    .color(if selected { theme::TEXT } else { theme::TEXT_DIM }),
            );
            if selected {
                let rect = response.rect;
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom() + 2.0,
                    egui::Stroke::new(2.0, theme::ACCENT),
                );
            }
        }
    });
    ui.add(egui::Separator::default().spacing(4.0));
}

/// Stat card like the ones on the local console page.
fn remote_info_card(
    ui: &mut egui::Ui,
    title: &str,
    value: &str,
    fraction: Option<f32>,
    color: egui::Color32,
) {
    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).small().strong().color(theme::TEXT_FAINT));
        ui.add(egui::Label::new(RichText::new(value).monospace().color(theme::TEXT)).truncate());
        if let Some(fraction) = fraction {
            ui.add(egui::ProgressBar::new(fraction).desired_height(6.0).fill(color));
        }
    });
}

/// Full-page control of one server on a friend's panel, opened from the
/// sidebar. Mirrors the local server page: header with power buttons,
/// the redstone line, tabs (Console / Files / Players) and stat cards.
/// Only what a remote guest can actually do lives here.
pub fn show_remote_server(
    ui: &mut egui::Ui,
    host: &str,
    server_id: &str,
    command: &mut String,
    last_poll: &mut Option<Instant>,
) {
    let mut guard = state();
    let s = &mut *guard;
    let view = remote_access::view(host);

    // Another server than the one last shown: reset the page helpers.
    if s.remote_server != server_id {
        s.remote_server = server_id.to_string();
        s.remote_tab = 0;
        s.remote_filter.clear();
        s.remote_warnings_only = false;
        s.poll_alt = false;
        s.reset_files();
        *last_poll = None;
    }

    let can_view = view.perms.iter().any(|perm| perm == "view");
    let can_power = view.perms.iter().any(|perm| perm == "power");
    let can_console = view.perms.iter().any(|perm| perm == "console");
    let can_files = view.perms.iter().any(|perm| perm == "files_view");

    // Poll the status, alternating with the active tab's data.
    let due = last_poll.is_none_or(|at| at.elapsed() >= POLL_EVERY);
    if due && !view.busy {
        *last_poll = Some(Instant::now());
        let alt = s.poll_alt;
        s.poll_alt = !s.poll_alt;
        if alt && s.remote_tab == 1 && can_files {
            remote_access::request_with(host, "files_list", server_id, json!({"path": view.files_path}));
        } else if alt && s.remote_tab == 2 && can_view {
            remote_access::request(host, "players", server_id, "");
        } else {
            remote_access::request(host, "status", server_id, "");
        }
    }
    ui.ctx().request_repaint_after(POLL_EVERY);

    let host_panel = remote_access::shared_panels()
        .into_iter()
        .find(|panel| panel.host == host);
    let host_known = host_panel.is_some();
    let host_label = host_panel.map(|panel| panel.label).unwrap_or_default();
    let info = view.servers.iter().find(|server| server.id == server_id);
    let name = info
        .map(|server| server.name.clone())
        .unwrap_or_else(|| "Serverul prietenului".to_string());
    let status_text = match view.status.as_str() {
        "Online" => "Online",
        "Starting" => "Pornire",
        "Stopping" => "Se oprește",
        "" => "…",
        _ => "Oprit",
    };
    let status_enum = match view.status.as_str() {
        "Online" => ServerStatus::Online,
        "Starting" => ServerStatus::Starting,
        "Stopping" => ServerStatus::Stopping,
        _ => ServerStatus::Offline,
    };
    let running = status_enum.is_running();
    // Config facts: the open server's status reply wins, the list fills gaps.
    let port = if view.port > 0 { view.port } else { info.map_or(0, |server| server.port) };
    let ram_mb = if view.ram_mb > 0 { view.ram_mb } else { info.map_or(0, |server| server.ram_mb) };
    let kind = if !view.kind.is_empty() {
        view.kind.clone()
    } else {
        info.map_or_default(|server| server.kind.clone())
    };
    let published = view.published || info.is_some_and(|server| server.published);

    // Header like a local server: name + badge + subtitle left, power right.
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_max_width((ui.available_width() - 470.0).max(220.0));
            ui.horizontal(|ui| {
                ui.label(RichText::new(name.as_str()).size(22.0).strong().color(theme::TEXT));
                theme::status_badge(ui, status_enum);
                if view.busy {
                    ui.spinner();
                }
            });
            let subtitle = if kind.is_empty() {
                format!("Pe panoul lui {host_label}")
            } else {
                format!("{kind} · {ram_mb} MB RAM · port {port} · {server_id}")
            };
            ui.add(
                egui::Label::new(RichText::new(subtitle.clone()).small().color(theme::TEXT_FAINT))
                    .truncate(),
            )
            .on_hover_text(subtitle);
        });

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if power_button(ui, "Forțează oprirea", theme::RED, can_power && running) {
                remote_access::request(host, "kill", server_id, "");
            }
            if power_button(
                ui,
                "Oprește",
                theme::ACCENT,
                can_power && matches!(status_enum, ServerStatus::Starting | ServerStatus::Online),
            ) {
                remote_access::request(host, "stop", server_id, "");
            }
            if power_button(ui, "Repornește", theme::AMBER, can_power && running) {
                remote_access::request(host, "restart", server_id, "");
            }
            if power_button(ui, "Pornește", theme::GREEN, can_power && status_enum == ServerStatus::Offline) {
                remote_access::request(host, "start", server_id, "");
            }
        });
    });

    if !host_known {
        ui.label(
            RichText::new("Această gazdă nu mai este în lista ta, a fost ștearsă. Întoarce-te la „Acces prieteni” și adaug-o din nou din Comunitate.")
                .small()
                .color(theme::RED),
        );
    }
    if !can_power && can_view {
        ui.label(
            RichText::new("Nu ai permisiunea „Pornește și oprește” de la gazdă. Cere-i să o bifeze pentru tine în fila Utilizatori a acestui server, pe panoul ei.")
                .small()
                .color(theme::TEXT_DIM),
        );
    }
    if !can_view && view.last_ok.is_some() {
        ui.label(
            RichText::new("Gazda nu ți-a dat acces la acest server încă. Trebuie să te adauge cu codul tău în fila Utilizatori a serverului ei.")
                .small()
                .color(theme::TEXT_DIM),
        );
    }

    // The redstone thread, like on a local server.
    ui.add_space(8.0);
    let short_name: String = name.chars().take(28).collect();
    let list_label = if published { "Publică" } else { "Privată" };
    theme::fir(ui, &short_name, list_label, "—", status_enum == ServerStatus::Online);
    ui.add_space(8.0);

    if !view.last_error.is_empty() {
        ui.label(RichText::new(&view.last_error).small().color(theme::RED));
        ui.add_space(4.0);
    } else if !view.message.is_empty() {
        // Host answers like "start: sent" or a refused permission.
        ui.label(RichText::new(&view.message).small().color(theme::TEXT_DIM));
        ui.add_space(4.0);
    }
    if !view.alert.is_empty() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Alertă: {}", view.alert)).strong().color(theme::RED));
            if ui.small_button("Ignoră").clicked() {
                remote_access::dismiss_alert(host);
            }
        });
        ui.add_space(4.0);
    }
    if view.last_ok.is_some_and(|at| at.elapsed() > Duration::from_secs(30)) {
        ui.label(
            RichText::new("Panoul gazdei nu răspunde de peste 30 de secunde. Este deschis și online?")
                .strong()
                .color(theme::RED),
        );
        ui.add_space(4.0);
    }
    if view.last_ok.is_some()
        && !view.servers.is_empty()
        && !view.servers.iter().any(|server| server.id == server_id)
    {
        ui.label(
            RichText::new("Acest server nu mai apare în lista de pe panoul gazdei (acces retras sau server șters).")
                .small()
                .color(theme::TEXT_DIM),
        );
        ui.add_space(4.0);
    }

    // Tabs, like a local server page.
    let before = s.remote_tab;
    remote_tabs(ui, &mut s.remote_tab);
    if s.remote_tab != before {
        *last_poll = None;
        s.poll_alt = false;
        if s.remote_tab == 1 {
            s.reset_files();
            if !view.busy && can_files {
                remote_access::request_with(host, "files_list", server_id, json!({"path": ""}));
                *last_poll = Some(Instant::now());
            }
        }
    }
    ui.add_space(10.0);

    match s.remote_tab {
        1 => {
            if can_files {
                show_files(ui, s, host, server_id, &view);
            } else if can_view {
                ui.label(
                    RichText::new("Nu ai permisiunea „Vede fișierele” de la gazdă. Cere-i să o bifeze pentru tine în fila Utilizatori a acestui server, pe panoul ei.")
                        .small()
                        .color(theme::TEXT_DIM),
                );
            } else {
                ui.label(
                    RichText::new("Gazda nu ți-a dat acces la acest server încă.")
                        .small()
                        .color(theme::TEXT_DIM),
                );
            }
        }
        2 => {
            if !can_view {
                ui.label(
                    RichText::new("Gazda nu ți-a dat acces la acest server încă.")
                        .small()
                        .color(theme::TEXT_DIM),
                );
            } else if !view.players_loaded {
                ui.label(
                    RichText::new("Se încarcă listele de pe panoul gazdei…")
                        .small()
                        .color(theme::TEXT_DIM),
                );
            } else {
                for (title, names) in [
                    ("Operatori", &view.players_ops),
                    ("Whitelist", &view.players_whitelist),
                    ("Banați", &view.players_banned),
                ] {
                    ui.label(
                        RichText::new(format!("{title} · {}", names.len()))
                            .strong()
                            .color(theme::TEXT),
                    );
                    if names.is_empty() {
                        ui.label(RichText::new("Nimeni aici încă.").small().color(theme::TEXT_DIM));
                    } else {
                        for player in names {
                            ui.label(RichText::new(player.as_str()).color(theme::TEXT));
                        }
                    }
                    ui.add_space(8.0);
                }
                ui.label(
                    RichText::new("Listele sunt citite de pe panoul gazdei; le administrează gazda.")
                        .small()
                        .color(theme::TEXT_FAINT),
                );
            }
        }
        _ => {
            if can_view {
                // Stat cards, like the local console page.
                let uptime = view
                    .uptime_secs
                    .map(crate::ui::console::format_uptime)
                    .unwrap_or_else(|| "—".to_string());
                let cpu_text = if running {
                    format!("{:.1}%", view.cpu_percent)
                } else {
                    "—".to_string()
                };
                let used_mb = view.ram_bytes as f32 / 1_048_576.0;
                let ram_text = if running {
                    format!("{used_mb:.0} / {ram_mb} MB")
                } else {
                    format!("— / {ram_mb} MB")
                };
                let java_text = if view.java_path.is_empty() {
                    "—".to_string()
                } else {
                    view.java_path.clone()
                };
                let cards: [(&str, String, Option<f32>, egui::Color32); 7] = [
                    ("STARE", status_text.to_string(), None, theme::status_color(status_enum)),
                    ("FUNCȚIONARE", uptime, None, theme::TEXT_FAINT),
                    (
                        "PORT",
                        if port > 0 { port.to_string() } else { "—".to_string() },
                        None,
                        theme::TEXT_FAINT,
                    ),
                    (
                        "PROCESOR",
                        cpu_text,
                        running.then(|| (view.cpu_percent / 100.0).clamp(0.0, 1.0)),
                        theme::GREEN,
                    ),
                    (
                        "MEMORIE",
                        ram_text,
                        running.then(|| (used_mb / (ram_mb.max(1) as f32)).clamp(0.0, 1.0)),
                        theme::ACCENT,
                    ),
                    ("DISC", "—".to_string(), None, theme::TEXT_FAINT),
                    ("JAVA", java_text, None, theme::TEXT_FAINT),
                ];
                ui.columns(cards.len(), |columns| {
                    for (column, (title, value, fraction, color)) in columns.iter_mut().zip(cards) {
                        remote_info_card(column, title, &value, fraction, color);
                    }
                });
                ui.add_space(6.0);

                // Console filter row, like the local console.
                let needle = s.remote_filter.trim().to_ascii_lowercase();
                let warnings_only = s.remote_warnings_only;
                let level_of = |line: &str| crate::ui::console::classify(line);
                let visible = |line: &str| {
                    let level = level_of(line);
                    (!warnings_only
                        || matches!(
                            level,
                            crate::ui::console::LogLevel::Warn | crate::ui::console::LogLevel::Error
                        ))
                        && (needle.is_empty() || line.to_ascii_lowercase().contains(&needle))
                };
                let visible_count = view.log.iter().filter(|line| visible(line)).count();
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut s.remote_filter)
                            .hint_text("Caută în consolă…")
                            .desired_width(240.0),
                    );
                    ui.checkbox(&mut s.remote_warnings_only, "Doar avertismente și erori");
                    ui.label(
                        RichText::new(format!("{visible_count} linii"))
                            .small()
                            .color(theme::TEXT_DIM),
                    );
                });
                ui.add_space(4.0);

                egui::Frame::new()
                    .fill(theme::BG_CONSOLE)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(320.0)
                            .stick_to_bottom(true)
                            .id_salt("remote_server_console")
                            .show(ui, |ui| {
                                if view.log.is_empty() {
                                    ui.label(
                                        RichText::new("Ieșirea consolei va apărea aici.")
                                            .small()
                                            .color(theme::TEXT_FAINT),
                                    );
                                } else {
                                    for line in &view.log {
                                        if !visible(line) {
                                            continue;
                                        }
                                        let level = level_of(line);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(line.as_str())
                                                    .monospace()
                                                    .small()
                                                    .color(level.color()),
                                            )
                                            .wrap(),
                                        );
                                    }
                                }
                            });
                    });

                ui.add_space(6.0);
                if can_console {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(command)
                                .hint_text("Scrie o comandă, de exemplu: say salut")
                                .desired_width(360.0),
                        );
                        if ui.button("Trimite").clicked() && !command.trim().is_empty() {
                            remote_access::request(host, "say", server_id, command.trim());
                            command.clear();
                        }
                    });
                } else {
                    ui.label(
                        RichText::new("Poți vedea consola, dar gazda nu ți-a dat permisiunea „Trimite comenzi”.")
                            .small()
                            .color(theme::TEXT_DIM),
                    );
                }
            }

            let answered = view
                .last_ok
                .map_or("niciodată".to_string(), |at| format!("acum {}s", at.elapsed().as_secs()));
            ui.add_space(8.0);
            ui.label(
                RichText::new(format!("Diagnostic · ultimul răspuns de la gazdă: {answered}"))
                    .small()
                    .color(theme::TEXT_DIM),
            );
        }
    }
}

fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// Remote file browser for the open server. Only shown when the guest may view files.
fn show_files(ui: &mut egui::Ui, s: &mut UiState, host: &str, server: &str, view: &View) {
    let can_view = view.perms.iter().any(|perm| perm == "files_view");
    if !can_view {
        return;
    }
    let can_edit = view.perms.iter().any(|perm| perm == "files_edit");
    let here = view.files_path.clone();
    let go = |path: &str| {
        remote_access::request_with(host, "files_list", server, json!({"path": path}));
    };

    ui.add_space(8.0);
    ui.label(RichText::new(format!("Files · /{here}")).strong().color(theme::TEXT));
    ui.horizontal(|ui| {
        if ui.small_button("Top").clicked() {
            go("");
        }
        if ui.small_button("Up").clicked() {
            go(parent_of(&here));
        }
        if ui.small_button("Refresh").clicked() {
            go(&here);
        }
        if can_edit {
            ui.add(
                egui::TextEdit::singleline(&mut s.files_new)
                    .hint_text("New folder name")
                    .desired_width(160.0),
            );
            if ui.small_button("Create folder").clicked() && !s.files_new.trim().is_empty() {
                remote_access::request_with(
                    host,
                    "files_mkdir",
                    server,
                    json!({"path": here, "name": s.files_new.trim()}),
                );
                s.files_new.clear();
            }
        }
    });
    if view.files_truncated {
        ui.label(RichText::new("Showing the first 300 items.").small().color(theme::TEXT_DIM));
    }

    egui::ScrollArea::vertical().max_height(220.0).id_salt("remote_files").show(ui, |ui| {
        if view.files.is_empty() {
            ui.label(RichText::new("Empty folder.").small().color(theme::TEXT_DIM));
        }
        for file in &view.files {
            ui.horizontal(|ui| {
                let size = if file.is_dir {
                    "folder".to_string()
                } else {
                    crate::files::format_size(file.size)
                };
                let renaming = s.renaming.as_ref().is_some_and(|(rel, _)| *rel == file.rel);
                if renaming {
                    if let Some((_, name)) = s.renaming.as_mut() {
                        ui.add(egui::TextEdit::singleline(name).desired_width(180.0));
                    }
                    if ui.small_button("Salvează numele").clicked() {
                        if let Some((rel, name)) = s.renaming.take() {
                            remote_access::request_with(host, "files_rename", server, json!({"path": rel, "name": name.trim()}));
                        }
                    }
                    if ui.small_button("Renunță").clicked() {
                        s.renaming = None;
                    }
                    return;
                }
                let label = if file.is_dir { format!("{}/", file.name) } else { file.name.clone() };
                ui.label(RichText::new(label).color(theme::TEXT));
                ui.label(RichText::new(size).small().color(theme::TEXT_DIM));
                if file.is_dir {
                    if ui.small_button("Open").clicked() {
                        go(&file.rel);
                    }
                } else if crate::files::is_text_file(&file.name) && ui.small_button("Modifică").clicked() {
                    s.file_wanted = Some(file.rel.clone());
                    s.file_buffer_rel = None;
                    remote_access::request_with(host, "files_read", server, json!({"path": file.rel}));
                }
                if can_edit {
                    if ui.small_button("Rename").clicked() {
                        s.renaming = Some((file.rel.clone(), file.name.clone()));
                    }
                    if s.delete_armed.as_deref() == Some(file.rel.as_str()) {
                        if ui.small_button("Confirm delete").clicked() {
                            s.delete_armed = None;
                            remote_access::request_with(host, "files_delete", server, json!({"path": file.rel}));
                        }
                        if ui.small_button("Keep").clicked() {
                            s.delete_armed = None;
                        }
                    } else if ui.small_button("Delete").clicked() {
                        s.delete_armed = Some(file.rel.clone());
                    }
                }
            });
        }
    });

    // Text editor for the file the guest opened.
    let Some(wanted) = s.file_wanted.clone() else {
        return;
    };
    if let Some(open) = view.open_file.as_ref() {
        if open.rel == wanted && s.file_buffer_rel.as_deref() != Some(open.rel.as_str()) {
            s.file_buffer = open.content.clone();
            s.file_buffer_rel = Some(open.rel.clone());
        }
    }
    ui.add_space(4.0);
    ui.label(RichText::new(format!("Editing {wanted}")).color(theme::TEXT));
    if s.file_buffer_rel.is_none() {
        ui.label(RichText::new("Opening…").small().color(theme::TEXT_DIM));
    } else {
        ui.add(
            egui::TextEdit::multiline(&mut s.file_buffer)
                .code_editor()
                .desired_rows(12)
                .desired_width(f32::INFINITY)
                .interactive(can_edit),
        );
    }
    ui.horizontal(|ui| {
        if can_edit && s.file_buffer_rel.is_some() && ui.button("Save file").clicked() {
            remote_access::request_with(
                host,
                "files_write",
                server,
                json!({"path": wanted, "content": s.file_buffer}),
            );
        }
        if ui.button("Close editor").clicked() {
            s.reset_files();
        }
    });
}

/// Checkboxes per server. Every server of this panel gets a row.
fn perm_grid(ui: &mut egui::Ui, servers: &[(String, String)], grid: &mut Grid) {
    if servers.is_empty() {
        ui.label(RichText::new("No servers yet.").small().color(theme::TEXT_DIM));
        return;
    }
    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
        for (id, name) in servers {
            let flags = grid.entry(id.clone()).or_insert([false; PERM_COUNT]);
            ui.horizontal(|ui| {
                ui.label(RichText::new(name.as_str()).color(theme::TEXT));
                for (index, perm) in Perm::ALL.iter().enumerate() {
                    ui.checkbox(&mut flags[index], perm.label());
                }
            });
        }
    });
}

fn grants_from_grid(grid: &Grid) -> Vec<Grant> {
    grid.iter()
        .map(|(server, flags)| Grant {
            server: server.clone(),
            perms: Perm::ALL
                .iter()
                .zip(flags)
                .filter(|(_, on)| **on)
                .map(|(perm, _)| *perm)
                .collect(),
        })
        .filter(|grant| !grant.perms.is_empty())
        .collect()
}

fn grid_from_guest(guest: &Guest, servers: &[(String, String)]) -> Grid {
    servers
        .iter()
        .map(|(id, _)| {
            let mut flags = [false; PERM_COUNT];
            for (index, perm) in Perm::ALL.iter().enumerate() {
                flags[index] = guest.can(id, *perm);
            }
            (id.clone(), flags)
        })
        .collect()
}

/// One line for the guest list: "Server A: View console, Start / stop".
fn summary(guest: &Guest, servers: &[(String, String)]) -> String {
    if guest.grants.is_empty() && guest.role.is_some() {
        return "all servers (old access)".to_string();
    }
    if guest.grants.is_empty() {
        return "no servers".to_string();
    }
    guest
        .grants
        .iter()
        .map(|grant| {
            let name = servers
                .iter()
                .find(|(id, _)| *id == grant.server)
                .map_or(grant.server.as_str(), |(_, name)| name.as_str());
            let perms: Vec<&str> = grant.perms.iter().map(|perm| perm.label()).collect();
            format!("{name}: {}", perms.join(", "))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Users tab of one server: who has access to this server, and adding friends here.
/// Permissions shown and changed here are for this server only.
pub fn show_server_users(ui: &mut egui::Ui, server_id: &str, server_name: &str) {
    let mut guard = state();
    let s = &mut *guard;
    let servers = vec![(server_id.to_string(), server_name.to_string())];

    theme::tab_toolbar(
        ui,
        "Utilizatori",
        &format!(
            "Lipește codul trimis de prieten din panoul lui și alege ce poate face pe „{server_name}”. Implicit primește să vadă consola, să trimită comenzi și să pornească/oprească serverul — debifează ce nu trebuie să poată face. Numele nu dă niciun drept."
        ),
        |_| {},
    );

    ui.label(RichText::new("Adaugă un prieten după codul lui").color(theme::TEXT));
    ui.label(
        RichText::new("Lipește codul prietenului, cum ți l-a trimis el, și alege ce poate face pe acest server. Poți schimba oricând cu Modifică.")
            .small()
            .color(theme::TEXT_DIM),
    );
    if !s.users_perms_loaded {
        // View + Console + Power: a friend can actually run the server.
        // The host unticks whatever the friend must not do.
        s.users_perms = [true, true, true, false, false];
        s.users_perms_loaded = true;
    }
    ui.horizontal_wrapped(|ui| {
        for (index, perm) in Perm::ALL.iter().enumerate() {
            ui.checkbox(&mut s.users_perms[index], perm_label_ro(*perm));
        }
    });
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut s.users_name)
                .hint_text("Nume, ex. Ion")
                .desired_width(120.0),
        );
        ui.add(
            egui::TextEdit::singleline(&mut s.users_code)
                .hint_text("APK1.…")
                .desired_width(300.0),
        );
        if ui.button("Adaugă prietenul").clicked() {
            let perms: Vec<Perm> = Perm::ALL
                .iter()
                .enumerate()
                .filter(|(index, _)| s.users_perms[*index])
                .map(|(_, perm)| *perm)
                .collect();
            if perms.is_empty() {
                s.users_note.clear();
                s.users_error = "Alege cel puțin o permisiune.".to_string();
            } else {
            let grant = Grant { server: server_id.to_string(), perms };
            match remote_access::add_friend_grants(&s.users_name, &s.users_code, vec![grant]) {
                Ok(()) => {
                    s.users_error.clear();
                    s.users_note = "Prietenul a fost adăugat cu permisiunile alese.".to_string();
                    s.users_name.clear();
                    s.users_code.clear();
                }
                Err(err) => {
                    s.users_note.clear();
                    s.users_error = format!("{err:#}");
                }
            }
            }
        }
    });
    if !s.users_note.is_empty() {
        ui.label(RichText::new(&s.users_note).small().color(theme::TEXT_DIM));
    }
    if !s.users_error.is_empty() {
        ui.label(RichText::new(&s.users_error).small().color(theme::RED));
    }

    ui.add_space(8.0);
    ui.label(RichText::new("Cine are acces aici").color(theme::TEXT));
    let people: Vec<Guest> = remote_access::guests()
        .into_iter()
        .filter(|guest| guest.role.is_some() || guest.grants.iter().any(|grant| grant.server == server_id))
        .collect();
    if people.is_empty() {
        ui.label(RichText::new("Nimeni nu are acces la acest server încă.").small().color(theme::TEXT_DIM));
    }
    for guest in people {
        let tag = if guest.friend_key.is_some() { "prieten" } else { "invitație veche" };
        let editing_this = s.users_editing.as_ref().is_some_and(|(id, _)| *id == guest.id);
        ui.horizontal(|ui| {
            ui.label(RichText::new(guest.name.as_str()).color(theme::TEXT));
            ui.label(RichText::new(tag).small().color(theme::TEXT_DIM));
            ui.label(RichText::new(summary(&guest, &servers)).small().color(theme::TEXT_DIM));
            // Old full-access guests are changed in Remote access, so this page never drops them by accident.
            if guest.role.is_none() {
                if ui.small_button("Modifică").clicked() {
                    s.users_editing = Some((guest.id.clone(), grid_from_guest(&guest, &servers)));
                }
                if ui.small_button("Scoate de pe server").clicked() {
                    let kept: Vec<Grant> = guest.grants.iter().filter(|grant| grant.server != server_id).cloned().collect();
                    match remote_access::set_grants(&guest.id, kept) {
                        Ok(()) => s.users_error.clear(),
                        Err(err) => s.users_error = format!("{err:#}"),
                    }
                }
            }
        });
        if editing_this {
            let (id, mut grid) = s.users_editing.take().unwrap_or_default();
            let mut keep_open = true;
            let mut error = None;
            ui.indent(format!("users-{id}"), |ui| {
                perm_grid(ui, &servers, &mut grid);
                ui.horizontal(|ui| {
                    if ui.button("Salvează").clicked() {
                        // Keep this guest's rights on other servers; replace only this server's.
                        let mut merged: Vec<Grant> = guest.grants.iter().filter(|grant| grant.server != server_id).cloned().collect();
                        merged.extend(grants_from_grid(&grid).into_iter().filter(|grant| grant.server == server_id));
                        match remote_access::set_grants(&id, merged) {
                            Ok(()) => keep_open = false,
                            Err(err) => error = Some(format!("{err:#}")),
                        }
                    }
                    if ui.button("Renunță").clicked() {
                        keep_open = false;
                    }
                });
            });
            if let Some(message) = error {
                s.users_error = message;
            }
            if keep_open {
                s.users_editing = Some((id, grid));
            }
        }
    }
}

/// What the friend guide asks the app to do next.
pub enum GuideAction {
    Stay,
    Back,
    /// Open the remote page with this host selected.
    Open(String),
}

/// Plain Romanian name of a permission, for the Users tab.
fn perm_label_ro(perm: Perm) -> &'static str {
    match perm {
        Perm::View => "Vede consola",
        Perm::Console => "Trimite comenzi",
        Perm::Power => "Pornește și oprește",
        Perm::FilesView => "Vede fișierele",
        Perm::FilesEdit => "Editează fișierele",
    }
}

/// Shows the friend guide on the empty start screen, in plain Romanian.
pub fn show_friend_guide(ui: &mut egui::Ui) -> GuideAction {
    let mut action = GuideAction::Stay;

    if ui.button("← Înapoi").clicked() {
        action = GuideAction::Back;
    }
    ui.add_space(6.0);
    ui.label(RichText::new("Intră la un prieten").size(22.0).strong().color(theme::TEXT));
    ui.label(
        RichText::new("Gazda trebuie să fie deschisă și online, cu serverul pornit și listat public.")
            .color(theme::TEXT_DIM),
    );
    ui.add_space(10.0);

    egui::ScrollArea::vertical().show(ui, |ui| {
        // Step 1: your code, offered to the host.
        ui.label(RichText::new("1. Copiază codul tău și trimite-l gazdei.").strong().color(theme::TEXT));
        match remote_access::my_friend_code() {
            Some(code) => {
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(code.as_str()).small().monospace()).wrap());
                    if ui.button("Copiază codul").clicked() {
                        ui.ctx().copy_text(code.clone());
                    }
                });
            }
            None => {
                ui.label(
                    RichText::new(format!(
                        "Accesul la distanță nu pornește: {}",
                        remote_access::init_error().unwrap_or_else(|| "motiv necunoscut".to_string())
                    ))
                    .color(theme::RED),
                );
            }
        }
        ui.label(
            RichText::new("Gazda te adaugă cu el în fila Utilizatori a serverului ei și alege ce ai voie să faci.")
                .small()
                .color(theme::TEXT_DIM),
        );
        ui.add_space(12.0);

        // Step 2: add the host from Community discovery (no code from the host).
        ui.label(RichText::new("2. Adaugă gazda din Comunitate.").strong().color(theme::TEXT));
        ui.label(
            RichText::new("Apasă „Adaugă gazda” pe panoul prietenului, deschis acum. Nu ai nevoie de niciun server al tău pentru asta.")
                .small()
                .color(theme::TEXT_DIM),
        );
        crate::ui::community::show_host_discovery(ui);
        ui.add_space(12.0);

        // Step 3: the hosts you added.
        ui.label(RichText::new("3. Deschide serverul gazdei.").strong().color(theme::TEXT));
        let hosts = remote_access::shared_panels();
        if hosts.is_empty() {
            ui.label(
                RichText::new("Nicio gazdă adăugată încă. După pasul 2, apare aici.")
                    .small()
                    .color(theme::TEXT_DIM),
            );
        }
        for panel in hosts {
            let view = remote_access::view(&panel.host);
            ui.horizontal(|ui| {
                ui.label(RichText::new(panel.label.as_str()).color(theme::TEXT));
                if view.last_ok.is_some() {
                    ui.label(RichText::new("răspunde").small().color(theme::TEXT_DIM));
                } else {
                    ui.label(
                        RichText::new("nu a răspuns încă. Gazda trebuie să fie deschisă și online, iar tu să fii adăugat de ea în Utilizatori.")
                            .small()
                            .color(theme::RED),
                    );
                }
                if ui.button("Deschide serverul").clicked() {
                    action = GuideAction::Open(panel.host.clone());
                }
            });
            if !view.last_error.is_empty() {
                ui.label(RichText::new(&view.last_error).small().color(theme::RED));
            }
        }
    });

    action
}
