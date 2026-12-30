//! Small in-app folder browser. It avoids native dialog dependencies so the
//! single executable stays small and works the same on Windows and Linux.

use std::path::PathBuf;

use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};

use crate::{
    app::AetherApp,
    ui::{theme, widgets},
};

pub struct FolderPicker {
    pub current: PathBuf,
    pub entries: Vec<PathBuf>,
    pub error: Option<String>,
}

impl FolderPicker {
    pub fn new(start: PathBuf) -> Self {
        let current = start.canonicalize().unwrap_or(start);
        let mut picker = Self {
            current,
            entries: Vec::new(),
            error: None,
        };
        picker.refresh();
        picker
    }

    fn refresh(&mut self) {
        self.entries.clear();
        self.error = None;

        match std::fs::read_dir(&self.current) {
            Ok(read_dir) => {
                for entry in read_dir.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        self.entries.push(path);
                    }
                }
                self.entries.sort_by(|a, b| {
                    let a = a
                        .file_name()
                        .map(|name| name.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    let b = b
                        .file_name()
                        .map(|name| name.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    a.cmp(&b)
                });
            }
            Err(err) => self.error = Some(format!("Cannot read folder: {err}")),
        }
    }

    fn go(&mut self, path: PathBuf) {
        if path.is_dir() {
            self.current = path;
            self.refresh();
        }
    }

    fn up(&mut self) {
        if let Some(parent) = self.current.parent() {
            let parent = parent.to_path_buf();
            if parent != self.current {
                self.go(parent);
            }
        }
    }
}

pub fn show(ctx: &egui::Context, app: &mut AetherApp) {
    let Some(picker) = app.folder_picker.as_mut() else {
        return;
    };

    let mut up = false;
    let mut navigate: Option<PathBuf> = None;
    let mut chosen: Option<PathBuf> = None;
    let mut close = false;

    egui::Window::new("Choose base folder")
        .collapsible(false)
        .resizable(false)
        .default_width(560.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(theme::dialog_frame())
        .show(ctx, |ui| {
            ui.set_width(560.0);

            ui.horizontal(|ui| {
                if widgets::button(
                    ui,
                    "Up",
                    widgets::Kind::Secondary,
                    true,
                    egui::vec2(56.0, 28.0),
                )
                .clicked()
                {
                    up = true;
                }
                ui.add(
                    egui::Label::new(
                        RichText::new(picker.current.display().to_string())
                            .monospace()
                            .small()
                            .color(theme::TEXT_DIM),
                    )
                    .truncate(),
                );
            });

            ui.add_space(6.0);

            egui::Frame::new()
                .fill(theme::BG_CONSOLE)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(260.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_min_height(220.0);
                            ui.set_width(ui.available_width());

                            if let Some(error) = &picker.error {
                                ui.label(RichText::new(error).color(theme::LOG_ERROR));
                            } else if picker.entries.is_empty() {
                                ui.label(
                                    RichText::new("No subfolders here.")
                                        .small()
                                        .color(theme::TEXT_FAINT),
                                );
                            }

                            for path in &picker.entries {
                                let name = path
                                    .file_name()
                                    .map(|name| name.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                                let width = ui.available_width();
                                if widgets::button(
                                    ui,
                                    &format!("DIR   {name}"),
                                    widgets::Kind::Secondary,
                                    true,
                                    egui::vec2(width, 28.0),
                                )
                                .clicked()
                                {
                                    navigate = Some(path.clone());
                                }
                                ui.add_space(4.0);
                            }
                        });
                });

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if widgets::button(
                    ui,
                    "Use this folder",
                    widgets::Kind::Primary,
                    true,
                    egui::vec2(132.0, 32.0),
                )
                .clicked()
                {
                    chosen = Some(picker.current.clone());
                }
                if widgets::button(
                    ui,
                    "Cancel",
                    widgets::Kind::Secondary,
                    true,
                    egui::vec2(84.0, 32.0),
                )
                .clicked()
                {
                    close = true;
                }
            });
        });

    if up {
        picker.up();
    }
    if let Some(path) = navigate {
        picker.go(path);
    }
    if let Some(path) = chosen {
        if let Some(dialog) = app.create_dialog.as_mut() {
            dialog.base_dir = path.display().to_string();
        }
        close = true;
    }
    if close {
        app.folder_picker = None;
    }
}
