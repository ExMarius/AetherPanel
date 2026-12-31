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

    // ---- toolbar: breadcrumb on the left, folder actions on the right,
    // all on one level, like the toolbars of the other tabs ----
    let parent_rel = browser
        .rel
        .rsplit_once('/')
        .map(|(parent, _)| parent.to_string());
    ui.horizontal_wrapped(|ui| {
        if ui
            .add(egui::Button::new(RichText::new("Server").color(theme::TEXT)).frame(false))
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
        let count_text = if browser.loading {
            "se încarcă".to_string()
        } else {
            format!("{} elemente", browser.entries.len())
        };
        theme::chip(ui, &count_text, false);

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::small_primary_button(
                ui,
                RichText::new("+ Folder nou"),
                !browser.new_folder.trim().is_empty(),
            )
            .clicked()
            {
                create_folder = Some(browser.new_folder.trim().to_string());
            }
            ui.add(
                egui::TextEdit::singleline(&mut browser.new_folder)
                    .desired_width(170.0)
                    .hint_text("Nume folder nou"),
            );
            if theme::small_secondary_button(ui, RichText::new("Actualizează"), true).clicked() {
                refresh = true;
            }
            if theme::small_secondary_button(ui, RichText::new("Sus"), parent_rel.is_some())
                .clicked()
            {
                if let Some(parent) = &parent_rel {
                    navigate = Some(parent.clone());
                }
            }
        });
    });
    ui.add_space(8.0);

    // ---- selection bar: appears only when something is ticked ----
    let selected_count = browser.selected.len();
    if selected_count > 0 {
        theme::card_frame().show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("{selected_count} selectate"))
                        .strong()
                        .color(theme::TEXT),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut browser.move_to)
                        .hint_text("Folder destinație (gol = folderul serverului)")
                        .desired_width(220.0),
                );
                if theme::small_secondary_button(ui, RichText::new("Mută"), true).clicked() {
                    bulk = Some(BulkAction::Move);
                }
                ui.add(
                    egui::TextEdit::singleline(&mut browser.archive_name)
                        .hint_text("Nume arhivă")
                        .desired_width(140.0),
                );
                if theme::small_secondary_button(ui, RichText::new("Arhivează"), true).clicked() {
                    bulk = Some(BulkAction::Archive);
                }
                if theme::small_danger_button(ui, RichText::new("Șterge"), true).clicked() {
                    bulk = Some(BulkAction::Delete);
                }
                if theme::small_ghost_button(ui, RichText::new("Anulează selecția"), true).clicked()
                {
                    bulk = Some(BulkAction::Clear);
                }
            });
        });
        ui.add_space(8.0);
    }

    if let Some(error) = &browser.error {
        ui.label(RichText::new(error).small().color(theme::LOG_ERROR));
        ui.add_space(6.0);
    }

    // ---- files panel: header, then the table ----
    let panel_height = ui.available_height().max(150.0);
    egui::Frame::new()
        .fill(theme::BG_CARD)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_height(panel_height);
            ui.set_width(ui.available_width());

            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - 320.0).max(200.0));
                    let title = if browser.rel.is_empty() {
                        "Fișiere din rădăcina serverului".to_string()
                    } else {
                        format!("Fișiere din /{}", browser.rel)
                    };
                    ui.label(RichText::new(title).strong().color(theme::TEXT));
                    ui.label(
                        RichText::new(
                            "Trage fișiere pe panou pentru încărcare · bifează pentru operații în masă",
                        )
                        .small()
                        .color(theme::TEXT_FAINT),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new("Încarcă: trage fișierele aici")
                            .small()
                            .color(theme::TEXT_FAINT),
                    );
                });
            });
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(4.0);

            if browser.loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new("Se încarcă fișierele…")
                            .small()
                            .color(theme::TEXT_DIM),
                    );
                });
                return;
            }

            if browser.entries.is_empty() {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        RichText::new("Acest folder este gol.")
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
                        .num_columns(6)
                        .spacing([12.0, 5.0])
                        .striped(true)
                        .show(ui, |ui| {
                            let mut all = all_selected;
                            if ui
                                .checkbox(&mut all, "")
                                .on_hover_text("Selectează tot")
                                .changed()
                            {
                                toggle_all = Some(all);
                            }
                            for label in ["NUME", "TIP", "DIMENSIUNE", "MODIFICAT"] {
                                ui.label(
                                    RichText::new(label)
                                        .small()
                                        .strong()
                                        .color(theme::TEXT_FAINT),
                                );
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        RichText::new("ACȚIUNI")
                                            .small()
                                            .strong()
                                            .color(theme::TEXT_FAINT),
                                    );
                                },
                            );
                            ui.end_row();

                            for entry in entries {
                                let is_dir = entry.is_dir;
                                let name = entry.name.clone();
                                let rel = entry.rel.clone();
                                let is_renaming =
                                    renaming.as_ref().is_some_and(|(r, _)| *r == rel);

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
                                                egui::TextEdit::singleline(buffer)
                                                    .desired_width(240.0),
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
                                        if ui.small_button("Salvează").clicked() {
                                            commit = true;
                                        }
                                        if ui.small_button("Anulează").clicked() {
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
                                    let display =
                                        if is_dir { format!("{name}/") } else { name.clone() };
                                    ui.horizontal(|ui| {
                                        kind_icon(ui, &entry);
                                        let hover =
                                            if is_dir { "Deschide folderul" } else { "Deschide în editor" };
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(display).color(theme::TEXT),
                                                )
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

                                ui.label(
                                    RichText::new(kind_label(&entry))
                                        .small()
                                        .color(theme::TEXT_DIM),
                                );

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
                                ui.label(
                                    RichText::new(modified).small().color(theme::TEXT_DIM),
                                );

                                // Visible row actions, right aligned (mockup): open,
                                // rename, archive, delete. The name above does the same.
                                if is_renaming {
                                    ui.label("");
                                } else {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if theme::small_danger_button(
                                                ui,
                                                RichText::new("Șterge"),
                                                true,
                                            )
                                            .clicked()
                                            {
                                                delete_entry = Some(entry.clone());
                                            }
                                            if theme::small_secondary_button(
                                                ui,
                                                RichText::new("Arhivează"),
                                                true,
                                            )
                                            .clicked()
                                            {
                                                archive_entry = Some(entry.clone());
                                            }
                                            if theme::small_secondary_button(
                                                ui,
                                                RichText::new("Redenumește"),
                                                true,
                                            )
                                            .clicked()
                                            {
                                                renaming = Some((rel.clone(), name.clone()));
                                            }
                                            let open_label =
                                                if is_dir { "Deschide" } else { "Editează" };
                                            if theme::small_secondary_button(
                                                ui,
                                                RichText::new(open_label),
                                                true,
                                            )
                                            .clicked()
                                            {
                                                if is_dir {
                                                    navigate = Some(rel.clone());
                                                } else {
                                                    open_file = Some(entry.clone());
                                                }
                                            }
                                        },
                                    );
                                }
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
                "„{}” nu este un fișier text și nu poate fi deschis în editor.",
                entry.name
            ));
        }
    }
    if let Some(entry) = delete_entry {
        browser.pending_delete = Some(entry);
    }
}

/// Small colored square marking a folder, a jar or a plain file.
fn kind_icon(ui: &mut egui::Ui, entry: &FileEntry) {
    let color = if entry.is_dir {
        theme::AMBER
    } else if entry.name.to_ascii_lowercase().ends_with(".jar") {
        theme::RED_HI
    } else {
        theme::TEXT_FAINT
    };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect.shrink(1.0), CornerRadius::same(3), color);
}

/// Romanian type name shown in the table's Tip column.
fn kind_label(entry: &FileEntry) -> &'static str {
    if entry.is_dir {
        "Folder"
    } else if entry.name.to_ascii_lowercase().ends_with(".jar") {
        "Aplicație"
    } else if is_text_file(&entry.name) {
        "Fișier text"
    } else {
        "Fișier"
    }
}

/// Date and time of a Unix timestamp, in UTC, Romanian style: `31 dec 2026, 12:40`.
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
    const MONTHS: [&str; 12] = [
        "ian.", "feb.", "mar.", "apr.", "mai", "iun.", "iul.", "aug.", "sept.", "oct.", "nov.",
        "dec.",
    ];
    let month_name = MONTHS[(month - 1) as usize];
    format!("{day} {month_name} {year}, {hour:02}:{minute:02}")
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
    egui::Window::new("Șterge selecția")
        .collapsible(false)
        .resizable(false)
        .default_width(380.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(
                RichText::new(format!("Ștergi {} elemente selectate?", rels.len()))
                    .strong()
                    .color(theme::TEXT),
            );
            ui.label(
                RichText::new("Folderele sunt șterse împreună cu tot ce au înăuntru.")
                    .small()
                    .color(theme::TEXT_DIM),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("Șterge").color(Color32::WHITE))
                            .fill(theme::RED),
                    )
                    .clicked()
                {
                    confirm = true;
                }
                if ui
                    .add(egui::Button::new(RichText::new("Anulează").color(theme::TEXT_DIM)))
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

    egui::Window::new("Șterge")
        .collapsible(false)
        .resizable(false)
        .default_width(380.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(
                RichText::new(format!(
                    "Ștergi {} „{}”?",
                    if entry.is_dir { "folderul" } else { "fișierul" },
                    entry.name
                ))
                .strong()
                .color(theme::TEXT),
            );
            if entry.is_dir {
                ui.label(
                    RichText::new("Tot ce este în folder va fi șters.")
                        .small()
                        .color(theme::TEXT_DIM),
                );
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("Șterge").color(Color32::WHITE))
                            .fill(theme::RED),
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

    let title = format!("Editezi {}", editor.rel);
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
                        RichText::new("Se încarcă…")
                            .small()
                            .color(theme::TEXT_DIM),
                    );
                } else {
                    if ui
                        .add_enabled(
                            !editor.saving && server_dir.is_some(),
                            egui::Button::new(RichText::new("Salvează").color(Color32::WHITE))
                                .fill(theme::ACCENT)
                                .min_size(egui::vec2(78.0, 30.0)),
                        )
                        .clicked()
                    {
                        save = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Închide").color(theme::TEXT_DIM))
                                .min_size(egui::vec2(78.0, 30.0)),
                        )
                        .on_hover_text("Închide editorul (modificările nesalvate se pierd)")
                        .clicked()
                    {
                        close = true;
                    }

                    if editor.saving {
                        ui.spinner();
                        ui.label(
                            RichText::new("Se salvează…")
                                .small()
                                .color(theme::TEXT_DIM),
                        );
                    } else if let Some(status) = &editor.status {
                        ui.label(RichText::new(status).small().color(theme::GREEN));
                    } else if editor.content != editor.original {
                        ui.label(
                            RichText::new("Modificat — nesalvat")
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
                editor.error = Some("Folderul serverului pentru acest fișier nu a fost găsit.".to_string());
            }
        }
    }
    if close {
        app.editor = None;
    }
}
