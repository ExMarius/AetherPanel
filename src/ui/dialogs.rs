//! Popups: Java 21 one-click install, update confirmation and progress.

use eframe::egui::{self, Color32, RichText};

use crate::{app::AetherApp, models::UiCommand, ui::theme};

pub fn show(ctx: &egui::Context, app: &mut AetherApp) {
    show_java_missing(ctx, app);
    show_java_progress(ctx, app);
    show_update_confirm(ctx, app);
    show_update_progress(ctx, app);
}

fn show_java_missing(ctx: &egui::Context, app: &mut AetherApp) {
    if app.java_progress.is_some() {
        return;
    }
    let Some(id) = app.java_prompt.clone() else {
        return;
    };
    let Some(server) = app.servers.iter().find(|server| server.id == id) else {
        app.java_prompt = None;
        return;
    };
    let server_name = server.config.name.clone();
    let dir = server.dir.clone();
    let config = server.config.clone();

    let mut install = false;
    let mut cancel = false;

    egui::Window::new("Java 21 required")
        .collapsible(false)
        .resizable(false)
        .default_width(470.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_width(470.0);
            ui.label(
                RichText::new(format!("Server: {server_name}"))
                    .strong()
                    .color(theme::TEXT),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Java 21 nu este instalat. AetherPanel îl poate descărca automat (versiune portabilă ultra-ușoară, ~45 MB).",
                )
                .color(theme::TEXT),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Se instalează în folderul aplicației și pornește serverul imediat.",
                )
                .small()
                .color(theme::TEXT_DIM),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Instalează Java 21 & Pornește Serverul")
                                .color(Color32::WHITE),
                        )
                        .fill(theme::ACCENT)
                        .min_size(egui::vec2(0.0, 32.0)),
                    )
                    .clicked()
                {
                    install = true;
                }
                if ui
                    .add(egui::Button::new(
                        RichText::new("Anulează").color(theme::TEXT_DIM),
                    ))
                    .clicked()
                {
                    cancel = true;
                }
            });
        });

    if install {
        app.java_prompt = None;
        app.java_progress = Some((Some(0.0), "Starting Java 21 download...".to_string()));
        let _ = app.cmd_tx.send(UiCommand::InstallJavaAndStart { id, dir, config });
    }
    if cancel {
        app.java_prompt = None;
    }
}

fn progress_window(
    ctx: &egui::Context,
    title: &str,
    fraction: Option<f32>,
    text: &str,
) {
    egui::Window::new(title)
        .collapsible(false)
        .resizable(false)
        .default_width(430.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_width(430.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(text).small().color(theme::TEXT_DIM));
            });
            if let Some(fraction) = fraction {
                ui.add_space(4.0);
                ui.add(
                    egui::ProgressBar::new(fraction.clamp(0.0, 1.0))
                        .desired_height(8.0)
                        .fill(theme::ACCENT),
                );
            }
        });
}

fn show_java_progress(ctx: &egui::Context, app: &AetherApp) {
    if let Some((fraction, text)) = app.java_progress.clone() {
        progress_window(ctx, "Installing Java 21", fraction, &text);
    }
}

fn show_update_confirm(ctx: &egui::Context, app: &mut AetherApp) {
    if !app.update_confirm || app.update_progress.is_some() {
        return;
    }
    let Some(info) = app.update_available.clone() else {
        app.update_confirm = false;
        return;
    };
    let running = app
        .servers
        .iter()
        .filter(|server| server.status.is_running())
        .count();

    let mut confirm = false;
    let mut cancel = false;

    egui::Window::new("Update AetherPanel")
        .collapsible(false)
        .resizable(false)
        .default_width(440.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(
                RichText::new(format!("A newer version (v{}) is available.", info.version))
                    .strong()
                    .color(theme::TEXT),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "AetherPanel will download the new executable, replace itself and restart automatically.",
                )
                .small()
                .color(theme::TEXT_DIM),
            );
            if running > 0 {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "Ai {running} server(e) pornite. Actualizarea le va opri înainte de repornire."
                    ))
                    .color(theme::AMBER),
                );
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Actualizează acum").color(Color32::WHITE),
                        )
                        .fill(theme::ACCENT)
                        .min_size(egui::vec2(0.0, 32.0)),
                    )
                    .clicked()
                {
                    confirm = true;
                }
                if ui
                    .add(egui::Button::new(
                        RichText::new("Anulează").color(theme::TEXT_DIM),
                    ))
                    .clicked()
                {
                    cancel = true;
                }
            });
        });

    if confirm {
        app.update_confirm = false;
        app.update_error = None;
        app.update_progress = Some((Some(0.0), "Preparing update...".to_string()));
        let _ = app.cmd_tx.send(UiCommand::InstallUpdate {
            url: info.url,
            version: info.version,
        });
    }
    if cancel {
        app.update_confirm = false;
    }
}

fn show_update_progress(ctx: &egui::Context, app: &AetherApp) {
    if let Some((fraction, text)) = app.update_progress.clone() {
        progress_window(ctx, "Updating AetherPanel", fraction, &text);
    }
}
