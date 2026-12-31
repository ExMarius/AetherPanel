//! Start screen. No password any more: the first start asks only for a name,
//! then the panel opens directly. An old local account keeps its user name.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock},
};

use anyhow::{Context, Result};
use eframe::egui::{self, RichText};
use serde::{Deserialize, Serialize};

use crate::{auth, ui::theme};

/// Name of this panel's owner, shown in the panel. Not a password and gives no rights.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Profile {
    name: String,
}

static NAME: Mutex<String> = Mutex::new(String::new());
static PROFILE_PATH: OnceLock<PathBuf> = OnceLock::new();

fn name_guard() -> MutexGuard<'static, String> {
    NAME.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The name saved for this panel, or empty on the first start.
pub fn current_name() -> String {
    name_guard().clone()
}

/// Saves a new name (shown in Remote access). Empty names are refused.
pub fn save_name(name: &str) -> Result<()> {
    let name = name.trim().to_string();
    anyhow::ensure!(!name.is_empty(), "type a name");
    let path = PROFILE_PATH.get().context("the profile is not ready yet")?;
    let text = serde_json::to_string_pretty(&Profile { name: name.clone() }).context("cannot encode the name")?;
    fs::write(path, text).with_context(|| format!("cannot write {}", path.display()))?;
    *name_guard() = name;
    Ok(())
}

/// Login state of the window. Only a name, no password.
#[derive(Debug, Default)]
pub struct LoginState {
    /// Old local account, if one exists. Only its user name is kept (no password is asked).
    #[allow(dead_code)]
    pub account: Option<auth::Account>,
    pub unlocked: bool,
    pub name: String,
    pub error: Option<String>,
}

impl LoginState {
    /// Reads the saved name. With a name (or an old account) the panel opens directly.
    pub fn new(account: Option<auth::Account>, profile_path: &Path) -> Self {
        let _ = PROFILE_PATH.set(profile_path.to_path_buf());
        let saved = fs::read_to_string(profile_path)
            .ok()
            .and_then(|text| serde_json::from_str::<Profile>(&text).ok())
            .map(|profile| profile.name)
            .filter(|name| !name.trim().is_empty())
            .or_else(|| account.as_ref().map(|account| account.username.clone()))
            .unwrap_or_default();
        *name_guard() = saved.clone();
        Self {
            unlocked: !saved.trim().is_empty(),
            name: saved,
            account,
            error: None,
        }
    }

    /// Returns to the start screen, where the name is shown and the panel opens again.
    pub fn lock(&mut self) {
        self.unlocked = false;
        self.error = None;
    }
}

pub fn show(ui: &mut egui::Ui, login: &mut LoginState, _profile_path: &Path) {
    let first_start = login.name.trim().is_empty();
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(theme::BG_MAIN).inner_margin(egui::Margin::symmetric(20, 16)))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.2);
                egui::Frame::new()
                    .fill(theme::BG_PANEL)
                    .stroke(egui::Stroke::new(1.0, theme::BORDER))
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::symmetric(28, 24))
                    .show(ui, |ui| {
                        ui.set_width(340.0);
                        ui.label(
                            RichText::new(if first_start { "Welcome" } else { "AetherPanel" })
                                .size(20.0)
                                .strong()
                                .color(theme::TEXT),
                        );
                        ui.label(
                            RichText::new(if first_start {
                                "Type a name. You can change it later in Remote access."
                            } else {
                                "Continue as the name below."
                            })
                            .small()
                            .color(theme::TEXT_DIM),
                        );
                        ui.add_space(12.0);
                        ui.label(RichText::new("Name").color(theme::TEXT_DIM));
                        let edit = ui.add(egui::TextEdit::singleline(&mut login.name).desired_width(300.0));
                        ui.add_space(12.0);

                        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let clicked = ui
                            .add(
                                egui::Button::new(RichText::new("Continue").color(egui::Color32::WHITE))
                                    .fill(theme::ACCENT)
                                    .min_size(egui::vec2(300.0, 32.0)),
                            )
                            .clicked();
                        if clicked || enter {
                            match save_name(&login.name) {
                                Ok(()) => {
                                    login.unlocked = true;
                                    login.error = None;
                                }
                                Err(err) => login.error = Some(format!("{err:#}")),
                            }
                        }
                        if let Some(error) = &login.error {
                            ui.add_space(6.0);
                            ui.label(RichText::new(error).small().color(theme::LOG_ERROR));
                        }
                    });
            });
        });
}
