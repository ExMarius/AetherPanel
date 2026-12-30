//! Console tab: circular log buffer (max 5000 lines), colored log levels,
//! auto-scroll and a command input wired to the server stdin.

use std::collections::VecDeque;

use eframe::egui::{self, Color32, FontId, Margin, RichText, Stroke};
use tokio::sync::mpsc::UnboundedSender;

use crate::{
    app::ServerUi,
    models::{ServerStatus, UiCommand},
    ui::theme,
};

/// Hard limit of lines kept per server, so RAM can never grow forever.
pub const MAX_LOG_LINES: usize = 5_000;
const HISTORY_LIMIT: usize = 100;
const ROW_HEIGHT: f32 = 17.0;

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
                .hint_text("Filter lines")
                .desired_width(240.0),
        );
        ui.checkbox(&mut server.console_warnings_only, "Only warnings and errors");
        ui.label(
            RichText::new(format!("{} lines", server.logs.len()))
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
                    RichText::new("Console output will appear here.")
                        .small()
                        .color(theme::TEXT_FAINT),
                );
            });
        } else {
            let logs = &server.logs;
            let visible: Vec<usize> = logs
                .iter()
                .enumerate()
                .filter(|(_, entry)| matches_filter(entry, &needle, warnings_only))
                .map(|(index, _)| index)
                .collect();
            if visible.is_empty() {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        RichText::new("No lines match the filter.")
                            .small()
                            .color(theme::TEXT_FAINT),
                    );
                });
                return;
            }
            egui::ScrollArea::vertical()
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show_rows(ui, ROW_HEIGHT, visible.len(), |ui, range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for row in range {
                        let entry = &logs[visible[row]];
                        ui.add(
                            egui::Label::new(
                                RichText::new(&entry.text)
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

        let buttons_width = 138.0;
        let edit_width = (ui.available_width() - buttons_width).max(120.0);

        let edit = egui::TextEdit::singleline(&mut server.input)
            .hint_text("Send a command, e.g. say hello or stop")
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
                egui::Button::new(RichText::new("Send").color(Color32::WHITE))
                    .fill(theme::ACCENT)
                    .min_size(egui::vec2(58.0, 30.0)),
            )
            .clicked()
        {
            submit = true;
            response.request_focus();
        }

        if ui
            .add(
                egui::Button::new(RichText::new("Clear").color(theme::TEXT_DIM))
                    .min_size(egui::vec2(58.0, 30.0)),
            )
            .on_hover_text("Clear the console buffer (keeps the server running)")
            .clicked()
        {
            clear = true;
        }

        if !enabled && response.contains_pointer() {
            response.on_hover_text(format!(
                "Console input is available when the server is {} or {}.",
                ServerStatus::Starting.label(),
                ServerStatus::Online.label()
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
