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

/// Action chosen in the selection bar.
enum BulkAction {
    Move,
    Archive,
    Delete,
    Clear,
}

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
            loading: true,
            ..Default::default()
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
    let mut archive_entry: Option<FileEntry> = None;
    let mut create_folder: Option<String> = None;
    let mut rename_commit: Option<(String, String)> = None;
    let mut toggles: Vec<String> = Vec::new();
    let mut toggle_all: Option<bool> = None;
    let mut bulk: Option<BulkAction> = None;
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

    // ---- path: every part is a button, so any parent folder is one click away ----
    ui.horizontal(|ui| {
        if ui
            .add(egui::Button::new(RichText::new("Server folder").color(theme::TEXT)).frame(false))
            .clicked()
        {
            navigate = Some(String::new());
        }
        let mut prefix = String::new();
        for part in browser.rel.split('/').filter(|part| !part.is_empty()) {
            ui.label(RichText::new("/").color(theme::TEXT_FAINT));
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            let target = prefix.clone();
            if ui
                .add(egui::Button::new(RichText::new(part).color(theme::TEXT_DIM)).frame(false))
                .clicked()
            {
                navigate = Some(target);
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(egui::Button::new(RichText::new("Refresh").color(theme::TEXT_DIM)))
                .clicked()
            {
                refresh = true;
            }
        });
    });

    ui.horizontal(|ui| {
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
            RichText::new("Upload: drop files onto the list to copy them into this folder.")
                .small()
                .color(theme::TEXT_FAINT),
        );
    });

    // ---- selection bar: appears only when something is ticked ----
    let selected_count = browser.selected.len();
    if selected_count > 0 {
        theme::card_frame().show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("{selected_count} selected"))
                        .strong()
                        .color(theme::TEXT),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut browser.move_to)
                        .hint_text("Move to folder (empty = server folder)")
                        .desired_width(240.0),
                );
                if ui.button("Move").clicked() {
                    bulk = Some(BulkAction::Move);
                }
                ui.add(
                    egui::TextEdit::singleline(&mut browser.archive_name)
                        .hint_text("Archive name")
                        .desired_width(160.0),
                );
                if ui.button("Archive").clicked() {
                    bulk = Some(BulkAction::Archive);
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("Delete").color(Color32::WHITE))
                            .fill(theme::RED),
                    )
                    .clicked()
                {
                    bulk = Some(BulkAction::Delete);
                }
                if ui.button("Clear selection").clicked() {
                    bulk = Some(BulkAction::Clear);
                }
            });
        });
    }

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
        let all_selected = entries.iter().all(|entry| browser.selected.contains(&entry.rel));
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Grid::new("files_table")
                    .num_columns(5)
                    .spacing([16.0, 6.0])
                    .striped(true)
                    .show(ui, |ui| {
                        let mut all = all_selected;
                        if ui.checkbox(&mut all, "").on_hover_text("Select all").changed() {
                            toggle_all = Some(all);
                        }
                        ui.label(RichText::new("Name").small().strong().color(theme::TEXT_DIM));
                        ui.label(RichText::new("Size").small().strong().color(theme::TEXT_DIM));
                        ui.label(RichText::new("Modified (UTC)").small().strong().color(theme::TEXT_DIM));
                        ui.label("");
                        ui.end_row();

                        for entry in entries {
                            let is_dir = entry.is_dir;
                            let name = entry.name.clone();
                            let rel = entry.rel.clone();
                            let is_renaming = renaming.as_ref().is_some_and(|(r, _)| *r == rel);

                            let mut checked = browser.selected.contains(&rel);
                            if ui.checkbox(&mut checked, "").changed() {
                                toggles.push(rel.clone());
                            }

                            if is_renaming {
                                let mut commit = false;
                                let mut cancel = false;
                                ui.horizontal(|ui| {
                                    if let Some((_, buffer)) = renaming.as_mut() {
                                        let response = ui.add(
                                            egui::TextEdit::singleline(buffer).desired_width(240.0),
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
                                });
                                if commit {
                                    if let Some((_, buffer)) = renaming.take() {
                                        rename_commit = Some((rel.clone(), buffer));
                                    }
                                } else if cancel {
                                    renaming = None;
                                }
                            } else {
                                let display = if is_dir { format!("{name}/") } else { name.clone() };
                                let (icon, icon_color) = if is_dir {
                                    ("DIR", theme::AMBER)
                                } else {
                                    ("FILE", theme::TEXT_FAINT)
                                };
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(icon).small().strong().color(icon_color));
                                    let hover = if is_dir { "Open folder" } else { "Open in editor" };
                                    if ui
                                        .add(
                                            egui::Button::new(RichText::new(display).color(theme::TEXT))
                                                .frame(false),
                                        )
                                        .on_hover_text(hover)
                                        .clicked()
                                    {
                                        if is_dir {
                                            navigate = Some(rel.clone());
                                        } else {
                                            open_file = Some(entry.clone());
                                        }
                                    }
                                });
                            }

                            if is_dir {
                                ui.label(RichText::new("—").small().color(theme::TEXT_FAINT));
                            } else {
                                ui.label(
                                    RichText::new(format_size(entry.size))
                                        .small()
                                        .color(theme::TEXT_DIM),
                                );
                            }
                            let modified = entry
                                .modified
                                .map(format_time)
                                .unwrap_or_else(|| "—".to_string());
                            ui.label(RichText::new(modified).small().color(theme::TEXT_DIM));

                            // Row menu: rename, select, archive, delete.
                            ui.menu_button("...", |ui| {
                                if ui.button("Rename").clicked() {
                                    renaming = Some((rel.clone(), name.clone()));
                                }
                                if ui.button("Select").clicked() {
                                    toggles.push(rel.clone());
                                }
                                if ui.button("Archive").clicked() {
                                    archive_entry = Some(entry.clone());
                                }
                                if ui
                                    .add(egui::Button::new(
                                        RichText::new("Delete").color(theme::LOG_ERROR),
                                    ))
                                    .clicked()
                                {
                                    delete_entry = Some(entry.clone());
                                }
                            });
                            ui.end_row();
                        }
                    });
            });
    });

    // Ticks are applied after the table is drawn, so the table never changes mid-frame.
    if let Some(all) = toggle_all {
        browser.selected.clear();
        if all {
            browser.selected.extend(browser.entries.iter().map(|entry| entry.rel.clone()));
        }
    }
    for rel in toggles {
        if !browser.selected.remove(&rel) {
            browser.selected.insert(rel);
        }
    }

    if let Some(rel) = navigate {
        browser.selected.clear();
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
    if let Some(entry) = archive_entry {
        let _ = cmd_tx.send(UiCommand::ArchivePaths {
            id: server.id.clone(),
            dir: server.dir.clone(),
            rels: vec![entry.rel.clone()],
            parent: browser.rel.clone(),
            name: format!("{}-archive", entry.name),
        });
    }
    if let Some(action) = bulk {
        let rels: Vec<String> = browser.selected.iter().cloned().collect();
        match action {
            BulkAction::Move => {
                let dest = browser.move_to.trim().trim_matches('/').to_string();
                let _ = cmd_tx.send(UiCommand::MovePaths {
                    id: server.id.clone(),
                    dir: server.dir.clone(),
                    rels,
                    dest,
                });
                browser.selected.clear();
                browser.move_to.clear();
                browser.loading = true;
            }
            BulkAction::Archive => {
                let typed = browser.archive_name.trim().to_string();
                let name = if typed.is_empty() { "archive".to_string() } else { typed };
                let _ = cmd_tx.send(UiCommand::ArchivePaths {
                    id: server.id.clone(),
                    dir: server.dir.clone(),
                    rels,
                    parent: browser.rel.clone(),
                    name,
                });
                browser.selected.clear();
                browser.archive_name.clear();
                browser.loading = true;
            }
            BulkAction::Delete => {
                browser.pending_bulk_delete = Some(rels);
            }
            BulkAction::Clear => browser.selected.clear(),
        }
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

/// Date and time of a Unix timestamp, in UTC: `YYYY-MM-DD HH:MM`.
fn format_time(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (hour, minute) = (rem / 3600, (rem % 3600) / 60);
    // Civil date from days since 1970-01-01 (proleptic Gregorian calendar).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

/// Confirmation for deleting every ticked entry.
pub fn show_bulk_delete(ctx: &egui::Context, app: &mut AetherApp) {
    let Some(rels) = app.file_browser.pending_bulk_delete.clone() else {
        return;
    };
    let Some(server_id) = app.file_browser.server_id.clone() else {
        app.file_browser.pending_bulk_delete = None;
        return;
    };
    let Some(server) = app.servers.iter().find(|server| server.id == server_id) else {
        app.file_browser.pending_bulk_delete = None;
        return;
    };
    let dir = server.dir.clone();

    let mut confirm = false;
    let mut cancel = false;
    egui::Window::new("Delete selected")
        .collapsible(false)
        .resizable(false)
        .default_width(380.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(
                RichText::new(format!("Delete {} selected item(s)?", rels.len()))
                    .strong()
                    .color(theme::TEXT),
            );
            ui.label(
                RichText::new("Folders are deleted together with everything inside them.")
                    .small()
                    .color(theme::TEXT_DIM),
            );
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
                    .add(egui::Button::new(RichText::new("Cancel").color(theme::TEXT_DIM)))
                    .clicked()
                {
                    cancel = true;
                }
            });
        });

    if confirm {
        app.file_browser.pending_bulk_delete = None;
        app.file_browser.selected.clear();
        app.file_browser.loading = true;
        app.file_browser.error = None;
        for rel in rels {
            let _ = app.cmd_tx.send(UiCommand::DeletePath {
                id: server_id.clone(),
                dir: dir.clone(),
                rel,
            });
        }
    }
    if cancel {
        app.file_browser.pending_bulk_delete = None;
    }
}

pub fn show_delete_confirm(ctx: &egui::Context, app: &mut AetherApp) {
    show_bulk_delete(ctx, app);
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
