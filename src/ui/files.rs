//! Files tab: file list with folders, sizes, new folder, rename, delete, drag-and-drop
//! copy into the open folder, and the built-in text editor window. All disk work
//! happens on the tokio runtime.

use std::path::PathBuf;

use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};
use tokio::sync::mpsc::UnboundedSender;

use crate::{
    app::{AetherApp, FileBrowserState, FileEditorState, ServerUi},
    files::{format_size, is_text_file},
    models::{FileEntry, UiCommand},
    ui::theme,
};

pub fn show(
    ui: &mut egui::Ui,
    server: &mut ServerUi,
    browser: &mut FileBrowserState,
    editor: &mut Option<FileEditorState>,
    cmd_tx: &UnboundedSender<UiCommand>,
    height: f32,
) {
    // Reset the browser when another server is selected, then load its root.
    if browser.server_id.as_deref() != Some(server.id.as_str()) {
        *browser = FileBrowserState {
            server_id: Some(server.id.clone()),
            rel: String::new(),
            entries: Vec::new(),
            loading: true,
            error: None,
            pending_delete: None,
            new_folder: String::new(),
            renaming: None,
        };
        let _ = cmd_tx.send(UiCommand::ListFiles {
            id: server.id.clone(),
            dir: server.dir.clone(),
            rel: String::new(),
        });
    }

    let mut navigate: Option<String> = None;
    let mut refresh = false;
    let mut open_file: Option<FileEntry> = None;
    let mut delete_entry: Option<FileEntry> = None;
    let mut create_folder: Option<String> = None;
    let mut rename_commit: Option<(String, String)> = None;
    let mut renaming = browser.renaming.take();
    let dropped: Vec<PathBuf> = ui.ctx().input(|input| {
        input
            .raw
            .dropped_files
            .iter()
            .filter_map(|file| {
            // Files dropped without a path (bytes only) cannot be copied; skip them.
            let path = file.path().to_path_buf();
            (!path.as_os_str().is_empty()).then_some(path)
        })
            .collect()
    });

    ui.horizontal(|ui| {
        let can_back = !browser.rel.is_empty();
        if ui
            .add_enabled(
                can_back,
                egui::Button::new(RichText::new(".. Back").color(theme::TEXT)),
            )
            .clicked()
        {
            let parent = browser
                .rel
                .rsplit_once('/')
                .map(|(parent, _)| parent.to_string())
                .unwrap_or_default();
            navigate = Some(parent);
        }

        let path_label = if browser.rel.is_empty() {
            "Server folder".to_string()
        } else {
            format!("Server folder / {}", browser.rel)
        };
        ui.add(
            egui::Label::new(RichText::new(path_label).small().color(theme::TEXT_DIM))
                .truncate(),
        );

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(egui::Button::new(
                    RichText::new("Refresh").color(theme::TEXT_DIM),
                ))
                .clicked()
            {
                refresh = true;
            }
        });
    });

    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut browser.new_folder)
                .desired_width(220.0)
                .hint_text("New folder name"),
        );
        if ui
            .add_enabled(
                !browser.new_folder.trim().is_empty(),
                egui::Button::new("New folder"),
            )
            .clicked()
        {
            create_folder = Some(browser.new_folder.trim().to_string());
        }
        ui.label(
            RichText::new("Drop files onto the list to copy them into this folder.")
                .small()
                .color(theme::TEXT_FAINT),
        );
    });

    ui.add_space(4.0);

    if let Some(error) = &browser.error {
        ui.label(RichText::new(error).small().color(theme::LOG_ERROR));
        ui.add_space(4.0);
    }

    let frame = egui::Frame::new()
        .fill(theme::BG_CONSOLE)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(8, 8));

    frame.show(ui, |ui| {
        ui.set_height(height);
        ui.set_width(ui.available_width());

        if browser.loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Loading files...")
                        .small()
                        .color(theme::TEXT_DIM),
                );
            });
            return;
        }

        if browser.entries.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new("This folder is empty.")
                        .small()
                        .color(theme::TEXT_FAINT),
                );
            });
            return;
        }

        let entries = browser.entries.clone();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for entry in entries {
                    let is_dir = entry.is_dir;
                    let name = entry.name.clone();
                    let rel = entry.rel.clone();
                    let entry_for_open = entry.clone();
                    let entry_for_delete = entry.clone();
                    let is_renaming = renaming.as_ref().is_some_and(|(r, _)| *r == rel);

                    egui::Frame::new()
                        .fill(theme::BG_CARD)
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (badge, badge_color) = if is_dir {
                                    ("DIR", theme::AMBER)
                                } else {
                                    ("FILE", theme::TEXT_FAINT)
                                };
                                ui.label(
                                    RichText::new(badge).small().strong().color(badge_color),
                                );

                                if is_renaming {
                                    let mut commit = false;
                                    let mut cancel = false;
                                    if let Some((_, buffer)) = renaming.as_mut() {
                                        let response = ui.add(
                                            egui::TextEdit::singleline(buffer)
                                                .desired_width(260.0),
                                        );
                                        if response.lost_focus() {
                                            let (enter, escape) = ui.input(|input| {
                                                (
                                                    input.key_pressed(egui::Key::Enter),
                                                    input.key_pressed(egui::Key::Escape),
                                                )
                                            });
                                            commit = enter;
                                            cancel = escape;
                                        }
                                    }
                                    if ui.small_button("Save").clicked() {
                                        commit = true;
                                    }
                                    if ui.small_button("Cancel").clicked() {
                                        cancel = true;
                                    }
                                    if commit {
                                        if let Some((_, buffer)) = renaming.take() {
                                            rename_commit = Some((rel.clone(), buffer));
                                        }
                                    } else if cancel {
                                        renaming = None;
                                    }
                                } else {
                                    let display_name = if is_dir {
                                        format!("{name} /")
                                    } else {
                                        name.clone()
                                    };
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(display_name).color(theme::TEXT),
                                            )
                                            .frame(false),
                                        )
                                        .on_hover_text(if is_dir {
                                            "Open folder"
                                        } else {
                                            "Open in editor"
                                        })
                                        .clicked()
                                    {
                                        if is_dir {
                                            navigate = Some(rel.clone());
                                        } else {
                                            open_file = Some(entry_for_open);
                                        }
                                    }
                                }

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Delete")
                                                        .small()
                                                        .color(theme::LOG_ERROR),
                                                )
                                                .frame(false),
                                            )
                                            .on_hover_text("Delete this entry")
                                            .clicked()
                                        {
                                            delete_entry = Some(entry_for_delete);
                                        }
                                        if !is_renaming
                                            && ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new("Rename")
                                                            .small()
                                                            .color(theme::TEXT_DIM),
                                                    )
                                                    .frame(false),
                                                )
                                                .clicked()
                                        {
                                            renaming = Some((rel.clone(), name.clone()));
                                        }
                                        if !is_dir {
                                            ui.label(
                                                RichText::new(format_size(entry.size))
                                                    .small()
                                                    .color(theme::TEXT_DIM),
                                            );
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(4.0);
                }
            });
    });

    if let Some(rel) = navigate {
        browser.loading = true;
        browser.error = None;
        let _ = cmd_tx.send(UiCommand::ListFiles {
            id: server.id.clone(),
            dir: server.dir.clone(),
            rel,
        });
    }
    if refresh {
        browser.loading = true;
        browser.error = None;
        let _ = cmd_tx.send(UiCommand::ListFiles {
            id: server.id.clone(),
            dir: server.dir.clone(),
            rel: browser.rel.clone(),
        });
    }
    if let Some(name) = create_folder {
        browser.new_folder.clear();
        let _ = cmd_tx.send(UiCommand::CreateFolder {
            id: server.id.clone(),
            dir: server.dir.clone(),
            rel: browser.rel.clone(),
            name,
        });
    }
    if let Some((rel, new_name)) = rename_commit {
        let _ = cmd_tx.send(UiCommand::RenamePath {
            id: server.id.clone(),
            dir: server.dir.clone(),
            rel,
            new_name,
        });
    }
    if !dropped.is_empty() {
        let _ = cmd_tx.send(UiCommand::CopyIntoFolder {
            id: server.id.clone(),
            dir: server.dir.clone(),
            rel: browser.rel.clone(),
            sources: dropped,
        });
    }
    browser.renaming = renaming;
    if let Some(entry) = open_file {
        if is_text_file(&entry.name) {
            *editor = Some(FileEditorState {
                server_id: server.id.clone(),
                rel: entry.rel.clone(),
                content: String::new(),
                original: String::new(),
                loading: true,
                saving: false,
                error: None,
                status: None,
            });
            let _ = cmd_tx.send(UiCommand::ReadFile {
                id: server.id.clone(),
                dir: server.dir.clone(),
                rel: entry.rel,
            });
        } else {
            browser.error = Some(format!(
                "'{}' is not a text file, so it cannot be opened in the editor.",
                entry.name
            ));
        }
    }
    if let Some(entry) = delete_entry {
        browser.pending_delete = Some(entry);
    }
}

/// Confirmation popup shown before a file or folder is deleted.
pub fn show_delete_confirm(ctx: &egui::Context, app: &mut AetherApp) {
    let Some(entry) = app.file_browser.pending_delete.clone() else {
        return;
    };
    let Some(server_id) = app.file_browser.server_id.clone() else {
        app.file_browser.pending_delete = None;
        return;
    };
    let Some(server) = app.servers.iter().find(|server| server.id == server_id) else {
        app.file_browser.pending_delete = None;
        return;
    };
    let dir = server.dir.clone();

    let mut confirm = false;
    let mut cancel = false;

    egui::Window::new("Delete")
        .collapsible(false)
        .resizable(false)
        .default_width(380.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(
                RichText::new(format!(
                    "Delete {} '{}'?",
                    if entry.is_dir { "folder" } else { "file" },
                    entry.name
                ))
                .strong()
                .color(theme::TEXT),
            );
            if entry.is_dir {
                ui.label(
                    RichText::new("Everything inside the folder will be deleted.")
                        .small()
                        .color(theme::TEXT_DIM),
                );
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("Delete").color(Color32::WHITE))
                            .fill(theme::RED),
                    )
                    .clicked()
                {
                    confirm = true;
                }
                if ui
                    .add(egui::Button::new(
                        RichText::new("Cancel").color(theme::TEXT_DIM),
                    ))
                    .clicked()
                {
                    cancel = true;
                }
            });
        });

    if confirm {
        app.file_browser.pending_delete = None;
        app.file_browser.loading = true;
        app.file_browser.error = None;
        let _ = app.cmd_tx.send(UiCommand::DeletePath {
            id: server_id,
            dir,
            rel: entry.rel,
        });
    }
    if cancel {
        app.file_browser.pending_delete = None;
    }
}

/// Built-in text editor window with Save and Close.
pub fn show_editor(ctx: &egui::Context, app: &mut AetherApp) {
    if app.editor.is_none() {
        return;
    }
    let cmd_tx = app.cmd_tx.clone();

    let mut save = false;
    let mut close = false;

    let Some(editor) = app.editor.as_mut() else {
        return;
    };
    let server_dir = app
        .servers
        .iter()
        .find(|server| server.id == editor.server_id)
        .map(|server| server.dir.clone());

    let title = format!("Editing {}", editor.rel);
    egui::Window::new(title)
        .collapsible(false)
        .resizable(true)
        .default_size([760.0, 540.0])
        .min_size([520.0, 320.0])
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_min_width(520.0);
            ui.horizontal(|ui| {
                if editor.loading {
                    ui.spinner();
                    ui.label(
                        RichText::new("Loading...")
                            .small()
                            .color(theme::TEXT_DIM),
                    );
                } else {
                    if ui
                        .add_enabled(
                            !editor.saving && server_dir.is_some(),
                            egui::Button::new(RichText::new("Save").color(Color32::WHITE))
                                .fill(theme::ACCENT)
                                .min_size(egui::vec2(78.0, 30.0)),
                        )
                        .clicked()
                    {
                        save = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Close").color(theme::TEXT_DIM))
                                .min_size(egui::vec2(78.0, 30.0)),
                        )
                        .on_hover_text("Close the editor (unsaved changes are lost)")
                        .clicked()
                    {
                        close = true;
                    }

                    if editor.saving {
                        ui.spinner();
                        ui.label(
                            RichText::new("Saving...")
                                .small()
                                .color(theme::TEXT_DIM),
                        );
                    } else if let Some(status) = &editor.status {
                        ui.label(RichText::new(status).small().color(theme::GREEN));
                    } else if editor.content != editor.original {
                        ui.label(
                            RichText::new("Modified - not saved")
                                .small()
                                .color(theme::AMBER),
                        );
                    } else {
                        ui.label(RichText::new(&editor.rel).small().color(theme::TEXT_FAINT));
                    }
                }
            });

            if let Some(error) = &editor.error {
                ui.label(RichText::new(error).small().color(theme::LOG_ERROR));
            }

            ui.add_space(4.0);
            if !editor.loading {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut editor.content)
                                .code_editor()
                                .desired_width(f32::INFINITY)
                                .desired_rows(24),
                        );
                    });
            }
        });

    if save {
        editor.saving = true;
        editor.status = None;
        editor.error = None;
        match server_dir {
            Some(dir) => {
                let _ = cmd_tx.send(UiCommand::WriteFile {
                    id: editor.server_id.clone(),
                    dir,
                    rel: editor.rel.clone(),
                    content: editor.content.clone(),
                });
            }
            None => {
                editor.saving = false;
                editor.error = Some("The server folder for this file was not found.".to_string());
            }
        }
    }
    if close {
        app.editor = None;
    }
}
