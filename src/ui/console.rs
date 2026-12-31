//! Console tab: circular log buffer (max 5000 lines), colored log levels,
//! auto-scroll and a command input wired to the server stdin.

use std::{collections::VecDeque, time::Duration};

use eframe::egui::{self, Color32, CornerRadius, FontId, Margin, Pos2, RichText, Stroke};
use tokio::sync::mpsc::UnboundedSender;

use crate::{
    app::{GRAPH_POINTS, ServerUi},
    models::{ServerStatus, UiCommand},
    ui::theme,
};

/// Height of the stat cards row above the console.
const STATS_ROW_HEIGHT: f32 = 74.0;
/// Height of the live graphs under the console.
const GRAPH_HEIGHT: f32 = 120.0;
/// Rows above and below the console box: filter line and command line.
const FILTER_ROW_HEIGHT: f32 = 34.0;
const INPUT_ROW_HEIGHT: f32 = 50.0;
/// Spacing between the console, the command row and the graphs.
const GAP_HEIGHT: f32 = 24.0;

/// Hard limit of lines kept per server, so RAM can never grow forever.
pub const MAX_LOG_LINES: usize = 5_000;
const HISTORY_LIMIT: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    System,
    Plain,
    Warn,
    Error,
}

impl LogLevel {
    pub fn color(self) -> Color32 {
        match self {
            Self::System => theme::LOG_SYSTEM,
            Self::Plain => theme::LOG_INFO,
            Self::Warn => theme::LOG_WARN,
            Self::Error => theme::LOG_ERROR,
        }
    }
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub level: LogLevel,
    pub text: String,
}

/// Classify a log line to pick its color.
pub fn classify(line: &str) -> LogLevel {
    if line.starts_with("[Aether]") {
        return LogLevel::System;
    }
    let upper = line.to_ascii_uppercase();
    if upper.contains("ERROR")
        || upper.contains("SEVERE")
        || upper.contains("FATAL")
        || upper.contains("EXCEPTION")
        || upper.contains("CAUSED BY:")
    {
        LogLevel::Error
    } else if upper.contains("WARN") {
        LogLevel::Warn
    } else {
        LogLevel::Plain
    }
}

/// Append a line and drop the oldest ones above `MAX_LOG_LINES`.
pub fn push_log(logs: &mut VecDeque<LogEntry>, line: String) {
    let level = classify(&line);
    logs.push_back(LogEntry { level, text: line });
    while logs.len() > MAX_LOG_LINES {
        logs.pop_front();
    }
}

/// Whether a line passes the console filters. `needle_lower` must already be lowercase.
pub fn matches_filter(entry: &LogEntry, needle_lower: &str, warnings_only: bool) -> bool {
    if warnings_only && !matches!(entry.level, LogLevel::Warn | LogLevel::Error) {
        return false;
    }
    needle_lower.is_empty() || entry.text.to_ascii_lowercase().contains(needle_lower)
}

/// Console page, laid out like the mockup: the stat cards in one row on top,
/// the console and command row full width, live CPU and RAM graphs underneath.
pub fn page(ui: &mut egui::Ui, server: &mut ServerUi, cmd_tx: &UnboundedSender<UiCommand>) {
    // Uptime and graphs keep moving while the page is open.
    ui.ctx().request_repaint_after(Duration::from_secs(1));

    // No scroll around the whole page: scrolling it would move the console box and
    // clip its text. The console takes what is left after the other rows.
    let total_width = ui.available_width();
    let total_height = ui.available_height();
    let console_height = (total_height
        - STATS_ROW_HEIGHT
        - GRAPH_HEIGHT
        - FILTER_ROW_HEIGHT
        - INPUT_ROW_HEIGHT
        - GAP_HEIGHT)
        .max(160.0);

    stat_row(ui, server);
    ui.add_space(6.0);

    show(ui, server, cmd_tx, console_height);

    ui.add_space(8.0);
    let chart_width = ((total_width - 12.0) / 2.0).max(150.0);
    let ram_max = (server.config.ram_mb as f32)
        .max(server.ram_history.iter().copied().fold(1.0, f32::max));
    ui.horizontal(|ui| {
        chart(ui, "Procesor", &server.cpu_history, 100.0, "%", theme::GREEN, chart_width);
        chart(ui, "Memorie", &server.ram_history, ram_max, "MB", theme::ACCENT, chart_width);
    });
}

/// Stat cards in one row: status, uptime, port, CPU, RAM, disk, Java.
fn stat_row(ui: &mut egui::Ui, server: &ServerUi) {
    let running = server.status.is_running();
    let ram_mb = server.ram_bytes as f32 / 1_048_576.0;
    let allocated = server.config.ram_mb.max(1) as f32;

    let uptime = match server.started_at {
        Some(at) => format_uptime(at.elapsed().as_secs()),
        None => "—".to_string(),
    };
    let cpu = if running { format!("{:.1}%", server.cpu_percent) } else { "—".to_string() };
    let ram = if running {
        format!("{ram_mb:.0} / {} MB", server.config.ram_mb)
    } else {
        format!("— / {} MB", server.config.ram_mb)
    };
    // Measured in the background; shows "calculating…" until the first result.
    let disk = match server.disk_bytes {
        Some(bytes) => crate::files::format_size(bytes),
        None => "se calculează…".to_string(),
    };
    let port = server.config.port.to_string();

    let cards: [(&str, String, Option<f32>, Color32); 7] = [
        ("STARE", theme::status_label_ro(server.status).to_string(), None, theme::status_color(server.status)),
        ("FUNCȚIONARE", uptime, None, theme::TEXT_FAINT),
        ("PORT", port, None, theme::TEXT_FAINT),
        (
            "PROCESOR",
            cpu,
            running.then(|| (server.cpu_percent / 100.0).clamp(0.0, 1.0)),
            theme::GREEN,
        ),
        (
            "MEMORIE",
            ram,
            running.then(|| (ram_mb / allocated).clamp(0.0, 1.0)),
            theme::ACCENT,
        ),
        ("DISC", disk, None, theme::TEXT_FAINT),
        ("JAVA", server.config.java_path.clone(), None, theme::TEXT_FAINT),
    ];
    ui.columns(cards.len(), |columns| {
        for (column, (title, value, fraction, color)) in columns.iter_mut().zip(cards) {
            info_card(column, title, &value, fraction, color);
        }
    });
}

fn info_card(ui: &mut egui::Ui, title: &str, value: &str, fraction: Option<f32>, color: Color32) {
    theme::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).small().strong().color(theme::TEXT_FAINT));
        ui.add(egui::Label::new(RichText::new(value).monospace().color(theme::TEXT)).truncate());
        if let Some(fraction) = fraction {
            ui.add(egui::ProgressBar::new(fraction).desired_height(6.0).fill(color));
        }
    });
}

/// One live graph: the newest sample is on the right, `max` is the top edge.
fn chart(
    ui: &mut egui::Ui,
    title: &str,
    values: &VecDeque<f32>,
    max: f32,
    unit: &str,
    color: Color32,
    width: f32,
) {
    theme::card_frame().show(ui, |ui| {
        ui.set_width(width - 24.0);
        let current = values.back().map_or_else(|| "—".to_string(), |v| format!("{v:.1} {unit}"));
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).small().strong().color(theme::TEXT_FAINT));
            ui.label(RichText::new(current).monospace().color(theme::TEXT));
        });
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), GRAPH_HEIGHT - 42.0),
            egui::Sense::hover(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::same(4), theme::BG_CONSOLE);
        let middle = rect.bottom() - rect.height() * 0.5;
        painter.line_segment(
            [Pos2::new(rect.left(), middle), Pos2::new(rect.right(), middle)],
            Stroke::new(1.0, theme::BORDER),
        );

        let points = values.len();
        if points >= 2 {
            let step = rect.width() / (GRAPH_POINTS as f32 - 1.0);
            let line: Vec<Pos2> = values
                .iter()
                .enumerate()
                .map(|(index, value)| {
                    let x = rect.right() - (points - 1 - index) as f32 * step;
                    let fraction = (value / max.max(1.0)).clamp(0.0, 1.0);
                    Pos2::new(x, rect.bottom() - fraction * rect.height())
                })
                .collect();
            for pair in line.windows(2) {
                painter.line_segment([pair[0], pair[1]], Stroke::new(2.0, color));
            }
        }
    });
}

/// 1d 02:03:04 or 02:03:04.
pub fn format_uptime(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let minutes = (secs % 3_600) / 60;
    let seconds = secs % 60;
    if days > 0 {
        format!("{days}d {hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    }
}

/// Render the console area and the command input row.
pub fn show(
    ui: &mut egui::Ui,
    server: &mut ServerUi,
    cmd_tx: &UnboundedSender<UiCommand>,
    height: f32,
) {
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut server.console_filter)
                .hint_text("Caută în consolă…")
                .desired_width(240.0),
        );
        ui.checkbox(&mut server.console_warnings_only, "Doar avertismente și erori");
        ui.label(
            RichText::new(format!("{} linii", server.logs.len()))
                .small()
                .color(theme::TEXT_DIM),
        );
    });
    ui.add_space(4.0);

    let needle = server.console_filter.trim().to_ascii_lowercase();
    let warnings_only = server.console_warnings_only;

    let frame = egui::Frame::new()
        .fill(theme::BG_CONSOLE)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8));

    frame.show(ui, |ui| {
        ui.set_height(height);
        ui.set_width(ui.available_width());

        if server.logs.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new("Ieșirea consolei va apărea aici.")
                        .small()
                        .color(theme::TEXT_FAINT),
                );
            });
        } else {
            let logs = &server.logs;
            let mut visible: Vec<usize> = logs
                .iter()
                .enumerate()
                .filter(|(_, entry)| matches_filter(entry, &needle, warnings_only))
                .map(|(index, _)| index)
                .collect();
            // Blank lines at the end of the server output (the server prints a
            // few empty lines after startup) would take the bottom rows of the
            // box invisibly, so the newest text line would end above the bottom.
            // The display ends at the last line that has text; blanks inside the
            // output stay as they are.
            while visible
                .last()
                .is_some_and(|&index| logs[index].text.trim().is_empty())
            {
                visible.pop();
            }
            if visible.is_empty() {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        RichText::new("Nicio linie nu se potrivește filtrului.")
                            .small()
                            .color(theme::TEXT_FAINT),
                    );
                });
                return;
            }
            // Few lines: stack them from the bottom, like a terminal, so the newest
            // line sits at the bottom edge of the box.
            // Real height of one monospace line. show_rows must use the same value,
            // otherwise the scrolled text stops short of the box.
            let row_height = ui.ctx().fonts_mut(|fonts| fonts.row_height(&FontId::monospace(12.5)));
            let fits = visible.len() as f32 * row_height <= ui.available_height();
            if fits {
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for &index in visible.iter().rev() {
                        let entry = &logs[index];
                        ui.add(
                            egui::Label::new(
                                RichText::new(entry.text.trim_end())
                                    .font(FontId::monospace(12.5))
                                    .color(entry.level.color()),
                            )
                            .wrap_mode(egui::TextWrapMode::Extend)
                            .selectable(true),
                        );
                    }
                });
                return;
            }
            // Many lines: long lines scroll sideways instead of being cut off.
            // A stable id keeps the scroll state (stuck to the bottom) reliable
            // from frame to frame.
            // show_rows adds this Ui's item_spacing.y (8px in our theme) to every
            // row, but the labels below are drawn with 0 spacing, so the rows
            // would be compressed and stop short of the bottom by ~8px per
            // visible line. Zero the spacing here too, before show_rows reads it.
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::both()
                .id_salt("console_logs")
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show_rows(ui, row_height, visible.len(), |ui, range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for row in range {
                        let entry = &logs[visible[row]];
                        ui.add(
                            egui::Label::new(
                                RichText::new(entry.text.trim_end())
                                    .font(FontId::monospace(12.5))
                                    .color(entry.level.color()),
                            )
                            .wrap_mode(egui::TextWrapMode::Extend)
                            .selectable(true),
                        );
                    }
                });
        }
    });

    ui.add_space(6.0);

    let enabled = server.status.accepts_commands();
    let mut submit = false;
    let mut clear = false;

    ui.horizontal(|ui| {
        // -- command history navigation (ArrowUp / ArrowDown) --
        if enabled {
            if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) && !server.history.is_empty() {
                let next = match server.history_index {
                    None => server.history.len() - 1,
                    Some(index) => index.saturating_sub(1),
                };
                server.history_index = Some(next);
                server.input = server.history[next].clone();
            }
            if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                if let Some(index) = server.history_index {
                    if index + 1 < server.history.len() {
                        server.history_index = Some(index + 1);
                        server.input = server.history[index + 1].clone();
                    } else {
                        server.history_index = None;
                        server.input.clear();
                    }
                }
            }
        }

        let buttons_width = 182.0;
        let edit_width = (ui.available_width() - buttons_width).max(120.0);

        let edit = egui::TextEdit::singleline(&mut server.input)
            .hint_text("Scrie o comandă, de exemplu: say salut")
            .font(FontId::monospace(13.0))
            .desired_width(edit_width)
            .margin(Margin::symmetric(10, 8));

        let response = ui.add_enabled(enabled, edit);

        if enabled
            && response.lost_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter))
        {
            submit = true;
            response.request_focus();
        }

        if ui
            .add_enabled(
                enabled,
                egui::Button::new(RichText::new("Trimite").color(Color32::WHITE))
                    .fill(theme::ACCENT)
                    .min_size(egui::vec2(76.0, 30.0)),
            )
            .clicked()
        {
            submit = true;
            response.request_focus();
        }

        if ui
            .add(
                egui::Button::new(RichText::new("Golește").color(theme::TEXT_DIM))
                    .min_size(egui::vec2(88.0, 30.0)),
            )
            .on_hover_text("Golește memoria consolei (serverul rămâne pornit)")
            .clicked()
        {
            clear = true;
        }

        if !enabled && response.contains_pointer() {
            response.on_hover_text(format!(
                "Comenzile sunt disponibile când serverul este {} sau {}.",
                theme::status_label_ro(ServerStatus::Starting),
                theme::status_label_ro(ServerStatus::Online)
            ));
        }
    });

    if submit {
        let line = server.input.trim().to_string();
        if !line.is_empty() {
            server.record(format!("Command: {line}"));
            let _ = cmd_tx.send(UiCommand::SendCommand {
                id: server.id.clone(),
                line: line.clone(),
            });
            server.history.push(line);
            if server.history.len() > HISTORY_LIMIT {
                server.history.remove(0);
            }
            server.history_index = None;
            server.input.clear();
        }
    }

    if clear {
        server.logs.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uptime_is_readable() {
        assert_eq!(format_uptime(0), "00:00:00");
        assert_eq!(format_uptime(3_725), "01:02:05");
        assert_eq!(format_uptime(90_061), "1d 01:01:01");
    }

    #[test]
    fn filter_matches_text_and_levels() {
        let warn = LogEntry { level: LogLevel::Warn, text: "[Server] WARN can not keep up".into() };
        let plain = LogEntry { level: LogLevel::Plain, text: "Done (2.1s)! For help".into() };
        assert!(matches_filter(&warn, "keep up", false));
        assert!(!matches_filter(&plain, "keep up", false));
        assert!(matches_filter(&plain, "", false));
        assert!(!matches_filter(&plain, "", true));
        assert!(matches_filter(&warn, "", true));
    }

    #[test]
    fn circular_buffer_never_exceeds_limit() {
        let mut logs = VecDeque::new();
        for index in 0..(MAX_LOG_LINES + 250) {
            push_log(&mut logs, format!("line {index}"));
        }
        assert_eq!(logs.len(), MAX_LOG_LINES);
        assert_eq!(logs.front().unwrap().text, "line 250");
        assert_eq!(
            logs.back().unwrap().text,
            format!("line {}", MAX_LOG_LINES + 249)
        );
    }

    #[test]
    fn log_levels_are_classified() {
        assert_eq!(classify("[Aether] Starting 'x'"), LogLevel::System);
        assert_eq!(classify("[12:00:00 WARN]: Can't keep up!"), LogLevel::Warn);
        assert_eq!(classify("[12:00:00 ERROR]: Something broke"), LogLevel::Error);
        assert_eq!(classify("java.lang.Exception: boom"), LogLevel::Error);
        assert_eq!(classify("[12:00:00 INFO]: Done (1.2s)!"), LogLevel::Plain);
    }
}
