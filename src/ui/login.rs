//! Local login screen. Shown before the panel until the user unlocks it.
//! With no account yet, it asks for a user name and password to create one.

use std::path::Path;

use eframe::egui::{self, RichText};

use crate::{auth, ui::theme};

/// Login state of the window. Not remote: this only guards the panel on this PC.
#[derive(Debug, Default)]
pub struct LoginState {
    pub account: Option<auth::Account>,
    pub unlocked: bool,
    pub user: String,
    pub pass: String,
    pub pass2: String,
    pub error: Option<String>,
}

impl LoginState {
    pub fn new(account: Option<auth::Account>) -> Self {
        Self {
            account,
            ..Default::default()
        }
    }

    /// Clears the typed password and returns to the login screen.
    pub fn lock(&mut self) {
        self.unlocked = false;
        self.pass.clear();
        self.pass2.clear();
        self.error = None;
    }
}

pub fn show(ui: &mut egui::Ui, login: &mut LoginState, account_path: &Path) {
    let creating = login.account.is_none();
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(egui::Color32::TRANSPARENT).inner_margin(egui::Margin::symmetric(20, 16)))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.16);
                ui.label(
                    RichText::new("AetherPanel")
                        .size(28.0)
                        .strong()
                        .color(theme::TEXT),
                );
                ui.label(
                    RichText::new("Minecraft server manager")
                        .small()
                        .color(theme::TEXT_DIM),
                );
                ui.add_space(16.0);
                egui::Frame::new()
                    .fill(theme::BG_CARD)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::symmetric(28, 24))
                    .show(ui, |ui| {
                        ui.set_width(340.0);
                        ui.label(
                            RichText::new(if creating { "Create the panel account" } else { "Log in" })
                                .size(20.0)
                                .strong()
                                .color(theme::TEXT),
                        );
                        ui.label(
                            RichText::new(if creating {
                                "This account is stored on this PC only."
                            } else {
                                "Enter the user name and password you chose."
                            })
                            .small()
                            .color(theme::TEXT_DIM),
                        );
                        ui.add_space(12.0);

                        ui.label(RichText::new("User name").color(theme::TEXT_DIM));
                        let user_edit = ui.add(egui::TextEdit::singleline(&mut login.user).desired_width(300.0));
                        ui.add_space(6.0);
                        ui.label(RichText::new("Password").color(theme::TEXT_DIM));
                        let pass_edit = ui.add(
                            egui::TextEdit::singleline(&mut login.pass)
                                .password(true)
                                .desired_width(300.0),
                        );
                        if creating {
                            ui.add_space(6.0);
                            ui.label(RichText::new("Repeat password").color(theme::TEXT_DIM));
                            ui.add(
                                egui::TextEdit::singleline(&mut login.pass2)
                                    .password(true)
                                    .desired_width(300.0),
                            );
                        }
                        ui.add_space(12.0);

                        let enter = (user_edit.lost_focus() || pass_edit.lost_focus())
                            && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let button = if creating { "Create account" } else { "Log in" };
                        let clicked = ui
                            .add(
                                egui::Button::new(RichText::new(button).color(egui::Color32::WHITE))
                                    .fill(theme::ACCENT)
                                    .min_size(egui::vec2(300.0, 32.0)),
                            )
                            .clicked();

                        if clicked || enter {
                            submit(login, account_path);
                        }
                        if let Some(error) = &login.error {
                            ui.add_space(6.0);
                            ui.label(RichText::new(error).small().color(theme::LOG_ERROR));
                        }
                    });
            });
        });
}

fn submit(login: &mut LoginState, account_path: &Path) {
    if let Some(account) = login.account.clone() {
        if auth::verify(&account, &login.user, &login.pass) {
            login.unlocked = true;
            login.pass.clear();
            login.error = None;
        } else {
            login.pass.clear();
            login.error = Some("Wrong user name or password.".to_string());
        }
        return;
    }

    if login.pass != login.pass2 {
        login.error = Some("The two passwords do not match.".to_string());
        return;
    }
    match auth::create(&login.user, &login.pass) {
        Ok(account) => match auth::save(account_path, &account) {
            Ok(()) => {
                login.account = Some(account);
                login.unlocked = true;
                login.pass.clear();
                login.pass2.clear();
                login.error = None;
            }
            Err(err) => login.error = Some(format!("{err:#}")),
        },
        Err(err) => login.error = Some(format!("{err:#}")),
    }
}
