//! Console tab: terminal-style card with a header bar, circular log buffer
//! (max 5000 lines), colored log levels, auto-scroll and a command prompt.

use std::collections::VecDeque;

use eframe::egui::{self, Color32, FontId, Margin, RichText, Stroke};
use tokio::sync::mpsc::UnboundedSender;

use crate::{
    app::ServerUi,
    models::{ServerStatus, UiCommand},
    ui::{theme, widgets},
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

/// Render the console card and the command prompt row.
pub fn show(
    ui: &mut egui::Ui,
    server: &mut ServerUi,
    cmd_tx: &UnboundedSender<UiCommand>,
    height: f32,
) {
    let height = height.max(140.0);
    let mut submit = false;
    let mut clear = false;

    let frame = egui::Frame::new()
        .fill(theme::BG_CONSOLE)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(Margin::same(0));

    frame.show(ui, |ui| {
        ui.set_height((height - 2.0).max(120.0));
        ui.set_width(ui.available_width());

        // ---- terminal header ----
        egui::Frame::new()
            .fill(theme::BG_PANEL)
            .corner_radius(egui::CornerRadius {
                nw: 9,
                ne: 9,
                sw: 0,
                se: 0,
            })
            .inner_margin(Margin::symmetric(12, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let color = if server.status.is_running() {
                        theme::GREEN
                    } else {
                        theme::TEXT_FAINT
                    };
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(7.0, 7.0), egui::Sense::hover());
                    ui.painter().circle_filled(rect.center(), 3.5, color);
                    ui.label(
                        RichText::new("SERVER CONSOLE")
                            .small()
                            .strong()
                            .color(theme::TEXT_DIM),
                    );
                    ui.label(
                        RichText::new(format!("{} lines", server.logs.len()))
                            .size(10.5)
                            .color(theme::TEXT_FAINT),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::button(
                            ui,
                            "Clear",
                            widgets::Kind::Ghost,
                            !server.logs.is_empty(),
                            egui::vec2(52.0, 24.0),
                        )
                        .on_hover_text("Clear the console buffer (keeps the server running)")
                        .clicked()
                        {
                            clear = true;
                        }
                    });
                });
            });

        // ---- log lines ----
        // Reserve the command row (about 50 px) so the outer card never
        // overflows the window; the log area takes whatever is left.
        let log_height = (ui.available_height() - 50.0 - 16.0).max(40.0);
        egui::Frame::new()
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_height(log_height);
                ui.set_width(ui.available_width());

                if server.logs.is_empty() {
                    ui.centered_and_justified(|ui| {
                        ui.vertical_centered(|ui| {
                            let (rect, _) = ui.allocate_exact_size(
                                egui::vec2(36.0, 36.0),
                                egui::Sense::hover(),
                            );
                            ui.painter().rect_filled(
                                rect,
                                egui::CornerRadius::same(9),
                                theme::BG_CARD,
                            );
                            ui.painter().text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                ">_",
                                FontId::monospace(13.0),
                                theme::ACCENT_HOVER,
                            );
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(if server.status.is_running() {
                                    "Waiting for server output..."
                                } else {
                                    "Console is idle"
                                })
                                .small()
                                .strong()
                                .color(theme::TEXT_DIM),
                            );
                            ui.label(
                                RichText::new(if server.status.is_running() {
                                    "New log lines will appear here."
                                } else {
                                    "Start the server to see live output."
                                })
                                .size(10.5)
                                .color(theme::TEXT_FAINT),
                            );
                        });
                    });
                } else {
                    egui::ScrollArea::both()
                        .stick_to_bottom(true)
                        .auto_shrink([false, false])
                        .show_rows(ui, ROW_HEIGHT, server.logs.len(), |ui, range| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for index in range {
                                let entry = &server.logs[index];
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

        // ---- command prompt ----
        let enabled = server.status.accepts_commands();
        egui::Frame::new()
            .fill(Color32::from_rgb(10, 16, 25))
            .corner_radius(egui::CornerRadius {
                nw: 0,
                ne: 0,
                sw: 9,
                se: 9,
            })
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());

                if enabled {
                    if ui.input(|i| i.key_pressed(egui::Key::ArrowUp))
                        && !server.history.is_empty()
                    {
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

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(
                        RichText::new(">")
                            .font(FontId::monospace(14.0))
                            .strong()
                            .color(if enabled {
                                theme::ACCENT_HOVER
                            } else {
                                theme::TEXT_FAINT
                            }),
                    );

                    let buttons_width = 72.0;
                    let edit_width = (ui.available_width() - buttons_width).max(120.0);
                    let edit = egui::TextEdit::singleline(&mut server.input)
                        .hint_text("Type a command and press Enter")
                        .font(FontId::monospace(13.0))
                        .desired_width(edit_width)
                        .margin(Margin::symmetric(9, 7));

                    let response = ui.add_enabled(enabled, edit);
                    if enabled
                        && response.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        submit = true;
                        response.request_focus();
                    }

                    if widgets::button(
                        ui,
                        "Send",
                        widgets::Kind::Primary,
                        enabled,
                        egui::vec2(64.0, 30.0),
                    )
                    .clicked()
                    {
                        submit = true;
                        response.request_focus();
                    }

                    if !enabled && response.contains_pointer() {
                        response.on_hover_text(format!(
                            "Console input is available when the server is {} or {}.",
                            ServerStatus::Starting.label(),
                            ServerStatus::Online.label()
                        ));
                    }
                });
            });
    });

    if submit {
        let line = server.input.trim().to_string();
        if !line.is_empty() {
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
