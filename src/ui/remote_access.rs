//! Remote access section of the Community tab: share this panel with someone,
//! or open a panel that someone shared with you.

use std::{
    sync::{Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant},
};

use eframe::egui::{self, RichText};

use crate::{
    remote_access::{self, Role},
    ui::theme,
};

const POLL_EVERY: Duration = Duration::from_secs(3);

#[derive(Default)]
struct UiState {
    host_name: String,
    host_control: bool,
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

pub fn show(ui: &mut egui::Ui) {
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
        ui.radio_value(&mut s.host_control, false, "View only");
        ui.radio_value(&mut s.host_control, true, "Full control");
        if ui.button("Create invitation").clicked() {
            let role = if s.host_control { Role::Control } else { Role::View };
            match remote_access::create_invite(&s.host_name, role) {
                Ok(text) => {
                    s.invite_text = text;
                    s.host_error.clear();
                    s.host_name.clear();
                }
                Err(err) => s.host_error = format!("{err:#}"),
            }
        }
    });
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
            ui.label(RichText::new(format!("{} · {}", guest.name, guest.role.label())).color(theme::TEXT));
            if ui.small_button("Revoke").clicked() {
                if let Err(err) = remote_access::revoke(&guest.id) {
                    s.host_error = format!("{err:#}");
                }
            }
        });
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
    let role = if view.role.is_empty() { "unknown" } else { view.role.as_str() };
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("Your access: {role}")).color(theme::TEXT));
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

    let can_control = view.role == "control";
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
            if can_control {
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
            } else {
                ui.label(
                    RichText::new("You have view access only. Ask for control access to start or stop.")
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
