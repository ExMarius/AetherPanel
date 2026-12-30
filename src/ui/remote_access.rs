//! Remote access section of the Community tab: share this panel with someone,
//! or open a panel that someone shared with you.

use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant},
};

use eframe::egui::{self, RichText};

use crate::{
    remote_access::{self, Grant, Guest, Perm},
    ui::theme,
};

/// Server id -> checkboxes, in the order of `Perm::ALL`.
type Grid = BTreeMap<String, [bool; 3]>;

const POLL_EVERY: Duration = Duration::from_secs(3);

#[derive(Default)]
struct UiState {
    host_name: String,
    new_grid: Grid,
    /// Guest being edited, with its checkboxes.
    editing: Option<(String, Grid)>,
    invite_text: String,
    host_error: String,
    shared_text: String,
    shared_error: String,
    selected_host: Option<String>,
    selected_server: Option<String>,
    command: String,
    last_poll: Option<Instant>,
}

static STATE: OnceLock<Mutex<UiState>> = OnceLock::new();

fn state() -> MutexGuard<'static, UiState> {
    STATE
        .get_or_init(|| Mutex::new(UiState::default()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `servers` are (id, name) of this panel's servers, used for the permission grid.
pub fn show(ui: &mut egui::Ui, servers: &[(String, String)]) {
    let mut guard = state();
    let s = &mut *guard;

    ui.label(RichText::new("Remote access").strong().color(theme::TEXT));
    ui.label(
        RichText::new(
            "Another person can view or control your servers while this panel is open. Messages go through public Nostr relays and are encrypted.",
        )
        .small()
        .color(theme::TEXT_DIM),
    );
    ui.add_space(6.0);

    // Host side: invitations and guests.
    ui.label(RichText::new("Give someone access").color(theme::TEXT));
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut s.host_name)
                .hint_text("Name, e.g. Ion")
                .desired_width(160.0),
        );
        if ui.button("Create invitation").clicked() {
            match remote_access::create_invite(&s.host_name, grants_from_grid(&s.new_grid)) {
                Ok(text) => {
                    s.invite_text = text;
                    s.host_error.clear();
                    s.host_name.clear();
                    s.new_grid.clear();
                }
                Err(err) => s.host_error = format!("{err:#}"),
            }
        }
    });
    ui.label(
        RichText::new("Permissions per server. View console is needed to see a server.")
            .small()
            .color(theme::TEXT_DIM),
    );
    perm_grid(ui, servers, &mut s.new_grid);
    if !s.invite_text.is_empty() {
        ui.label(
            RichText::new("Send this invitation to the person. It works while this panel is open.")
                .small()
                .color(theme::TEXT_DIM),
        );
        ui.add(egui::Label::new(RichText::new(s.invite_text.clone()).small().monospace()).wrap());
        if ui.button("Copy invitation").clicked() {
            ui.ctx().copy_text(s.invite_text.clone());
        }
    }
    if !s.host_error.is_empty() {
        ui.label(RichText::new(&s.host_error).small().color(theme::RED));
    }
    match remote_access::host_stats() {
        Some((relays, served, last)) => {
            let last = last.map_or("never".to_string(), |secs| format!("{secs}s ago"));
            ui.label(
                RichText::new(format!(
                    "Diagnostic · relays: {relays} · requests answered: {served} · last request: {last}"
                ))
                .small()
                .color(theme::TEXT_DIM),
            );
        }
        None => {}
    }
    for guest in remote_access::guests() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(guest.name.as_str()).color(theme::TEXT));
            ui.label(RichText::new(summary(&guest, servers)).small().color(theme::TEXT_DIM));
            if ui.small_button("Edit").clicked() {
                s.editing = Some((guest.id.clone(), grid_from_guest(&guest, servers)));
            }
            if ui.small_button("Revoke").clicked() {
                if s.editing.as_ref().is_some_and(|(id, _)| *id == guest.id) {
                    s.editing = None;
                }
                if let Err(err) = remote_access::revoke(&guest.id) {
                    s.host_error = format!("{err:#}");
                }
            }
        });
        let editing_this = s.editing.as_ref().is_some_and(|(id, _)| *id == guest.id);
        if editing_this {
            let (id, mut grid) = s.editing.take().unwrap_or_default();
            let mut keep_open = true;
            let mut error = None;
            ui.indent(id.clone(), |ui| {
                perm_grid(ui, servers, &mut grid);
                ui.horizontal(|ui| {
                    if ui.button("Save permissions").clicked() {
                        match remote_access::set_grants(&id, grants_from_grid(&grid)) {
                            Ok(()) => keep_open = false,
                            Err(err) => error = Some(format!("{err:#}")),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        keep_open = false;
                    }
                });
            });
            if let Some(message) = error {
                s.host_error = message;
            }
            if keep_open {
                s.editing = Some((id, grid));
            }
        }
    }

    // Guest side: panels shared with us.
    ui.add_space(10.0);
    ui.label(RichText::new("Panels shared with you").color(theme::TEXT));
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut s.shared_text)
                .hint_text("Paste an invitation (APR1.…)")
                .desired_width(360.0),
        );
        if ui.button("Add").clicked() {
            match remote_access::add_shared(&s.shared_text) {
                Ok(()) => {
                    s.shared_text.clear();
                    s.shared_error.clear();
                }
                Err(err) => s.shared_error = format!("{err:#}"),
            }
        }
    });
    if !s.shared_error.is_empty() {
        ui.label(RichText::new(&s.shared_error).small().color(theme::RED));
    }

    let shared = remote_access::shared_panels();
    if shared.is_empty() {
        ui.label(RichText::new("Nobody has shared a panel with you yet.").small().color(theme::TEXT_DIM));
    }
    for panel in shared {
        ui.horizontal(|ui| {
            let selected = s.selected_host.as_deref() == Some(panel.host.as_str());
            if ui.selectable_label(selected, panel.label.as_str()).clicked() {
                s.selected_host = Some(panel.host.clone());
                s.selected_server = None;
            }
            if ui.small_button("Remove").clicked() {
                if let Err(err) = remote_access::remove_shared(&panel.host) {
                    s.shared_error = format!("{err:#}");
                }
                if s.selected_host.as_deref() == Some(panel.host.as_str()) {
                    s.selected_host = None;
                }
            }
        });
    }

    if let Some(host) = s.selected_host.clone() {
        show_remote_panel(ui, s, &host);
    }
    ui.add_space(12.0);
}

fn show_remote_panel(ui: &mut egui::Ui, s: &mut UiState, host: &str) {
    let view = remote_access::view(host);

    // Poll the open server (or the server list) a few times per second.
    let due = s.last_poll.is_none_or(|at| at.elapsed() >= POLL_EVERY);
    if due && !view.busy {
        s.last_poll = Some(Instant::now());
        match s.selected_server.clone() {
            Some(server) => remote_access::request(host, "status", &server, ""),
            None => remote_access::request(host, "list", "", ""),
        }
    }
    ui.ctx().request_repaint_after(POLL_EVERY);

    ui.add_space(6.0);
    let access = if view.perms.is_empty() {
        "no access to the open server".to_string()
    } else {
        view.perms.join(", ")
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("Your access here: {access}")).color(theme::TEXT));
        if view.busy {
            ui.spinner();
        }
    });
    if !view.message.is_empty() {
        ui.label(RichText::new(&view.message).small().color(theme::TEXT_DIM));
    }

    let rtt = view.rtt_ms.map_or("—".to_string(), |ms| format!("{ms} ms"));
    let answered = view
        .last_ok
        .map_or("never".to_string(), |at| format!("{}s ago", at.elapsed().as_secs()));
    ui.label(
        RichText::new(format!(
            "Diagnostic · round-trip {rtt} · relays that accepted: {} · last answer: {answered}",
            view.relays
        ))
        .small()
        .color(theme::TEXT_DIM),
    );
    if !view.last_error.is_empty() {
        ui.label(RichText::new(&view.last_error).small().color(theme::RED));
    }
    if view.last_ok.is_some_and(|at| at.elapsed() > Duration::from_secs(30)) {
        ui.label(
            RichText::new("Panel not reachable: no answer for over 30 seconds. Is it open and online?")
                .strong()
                .color(theme::RED),
        );
    }
    if !view.alert.is_empty() {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Alert: {}", view.alert)).strong().color(theme::RED));
            if ui.small_button("Dismiss").clicked() {
                remote_access::dismiss_alert(host);
            }
        });
    }

    let can_power = view.perms.iter().any(|perm| perm == "power");
    let can_console = view.perms.iter().any(|perm| perm == "console");
    match s.selected_server.clone() {
        None => {
            let mut servers = view.servers.clone();
            servers.sort_by_key(|server| server.name.to_lowercase());
            if servers.is_empty() {
                ui.label(
                    RichText::new("No server list yet. It refreshes automatically.")
                        .small()
                        .color(theme::TEXT_DIM),
                );
            }
            for server in servers {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{} · {}", server.name, server.status)).color(theme::TEXT));
                    if ui.small_button("Open").clicked() {
                        s.selected_server = Some(server.id.clone());
                        s.command.clear();
                        s.last_poll = None;
                    }
                });
            }
        }
        Some(server_id) => {
            let name = view
                .servers
                .iter()
                .find(|server| server.id == server_id)
                .map_or_else(|| server_id.clone(), |server| server.name.clone());
            ui.horizontal(|ui| {
                if ui.small_button("Back").clicked() {
                    s.selected_server = None;
                    s.last_poll = None;
                }
                let status = if view.status.is_empty() { "…" } else { view.status.as_str() };
                ui.label(RichText::new(format!("{name} · {status}")).strong().color(theme::TEXT));
            });
            if can_power {
                ui.horizontal(|ui| {
                    if ui.button("Start").clicked() {
                        remote_access::request(host, "start", &server_id, "");
                    }
                    if ui.button("Restart").clicked() {
                        remote_access::request(host, "restart", &server_id, "");
                    }
                    if ui.button("Stop").clicked() {
                        remote_access::request(host, "stop", &server_id, "");
                    }
                    if ui.button("Force stop").clicked() {
                        remote_access::request(host, "kill", &server_id, "");
                    }
                });
            }
            if can_console {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut s.command)
                            .hint_text("Console command")
                            .desired_width(320.0),
                    );
                    if ui.button("Send").clicked() && !s.command.trim().is_empty() {
                        remote_access::request(host, "say", &server_id, s.command.trim());
                        s.command.clear();
                    }
                });
            }
            if !can_power && !can_console && !view.perms.is_empty() {
                ui.label(
                    RichText::new("You can view this server only.")
                        .small()
                        .color(theme::TEXT_DIM),
                );
            }
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for line in &view.log {
                        ui.add(egui::Label::new(RichText::new(line).monospace().small().color(theme::LOG_INFO)).wrap());
                    }
                });
        }
    }
}

/// Checkboxes per server. Every server of this panel gets a row.
fn perm_grid(ui: &mut egui::Ui, servers: &[(String, String)], grid: &mut Grid) {
    if servers.is_empty() {
        ui.label(RichText::new("No servers yet.").small().color(theme::TEXT_DIM));
        return;
    }
    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
        for (id, name) in servers {
            let flags = grid.entry(id.clone()).or_insert([false; 3]);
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
            let mut flags = [false; 3];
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
