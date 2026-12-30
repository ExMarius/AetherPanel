//! Small reusable UI building blocks: buttons, pills, stat cards and
//! sparklines. Keeping them here makes every screen look consistent.

use std::collections::VecDeque;

use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke, Ui};

use crate::{models::ServerStatus, ui::theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    Success,
    Warning,
    Danger,
    Ghost,
}

/// Uniform button with hover/disabled colors. Height is at least `min_size.y`.
pub fn button(
    ui: &mut Ui,
    text: &str,
    kind: Kind,
    enabled: bool,
    min_size: egui::Vec2,
) -> egui::Response {
    let (fill, stroke_color, text_color, framed) = if !enabled {
        (theme::BG_CARD, theme::BORDER, theme::TEXT_FAINT, true)
    } else {
        match kind {
            Kind::Primary => (theme::ACCENT, theme::ACCENT_HOVER, Color32::WHITE, true),
            Kind::Secondary => (theme::BG_CARD, theme::BORDER, theme::TEXT, true),
            Kind::Success => (
                Color32::from_rgb(21, 110, 79),
                theme::GREEN,
                Color32::WHITE,
                true,
            ),
            Kind::Warning => (
                Color32::from_rgb(146, 64, 14),
                theme::AMBER,
                Color32::WHITE,
                true,
            ),
            Kind::Danger => (
                Color32::from_rgb(153, 27, 27),
                theme::RED,
                Color32::WHITE,
                true,
            ),
            Kind::Ghost => (Color32::TRANSPARENT, theme::BORDER, theme::TEXT_DIM, false),
        }
    };

    let mut button = egui::Button::new(RichText::new(text).color(text_color))
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke_color))
        .corner_radius(CornerRadius::same(6))
        .min_size(min_size);
    if !framed {
        button = button.frame(false);
    }
    ui.add_enabled(enabled, button)
}

/// Status pill with a colored dot.
pub fn status_badge(ui: &mut Ui, status: ServerStatus) {
    let color = theme::status_color(status);
    egui::Frame::new()
        .fill(color.gamma_multiply(0.14))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.45)))
        .corner_radius(CornerRadius::same(20))
        .inner_margin(Margin::symmetric(9, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(6.0, 6.0), egui::Sense::hover());
                ui.painter().circle_filled(rect.center(), 3.0, color);
                ui.label(RichText::new(status.label()).small().strong().color(color));
            });
        });
}

/// Small rounded metadata chip.
pub fn chip(ui: &mut Ui, text: &str, color: Color32) {
    egui::Frame::new()
        .fill(theme::BG_CARD)
        .stroke(Stroke::new(1.0, theme::BORDER_SOFT))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().color(color));
        });
}

/// Square brand mark with the letter A.
pub fn brand_mark(ui: &mut Ui, size: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(9), theme::ACCENT);
    let inner = rect.shrink(size * 0.2);
    painter.rect_stroke(
        inner,
        CornerRadius::same(3),
        Stroke::new(1.4, Color32::from_rgba_unmultiplied(255, 255, 255, 220)),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "A",
        egui::FontId::proportional(size * 0.5),
        Color32::WHITE,
    );
    response
}

/// Underlined tab button, like the Pterodactyl navigation.
pub fn tab_button(ui: &mut Ui, selected: bool, label: &str) -> egui::Response {
    let color = if selected {
        theme::TEXT
    } else {
        theme::TEXT_DIM
    };
    let response = ui.add(
        egui::Button::new(RichText::new(label).strong().color(color))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .frame(false)
            .min_size(egui::vec2(0.0, 34.0)),
    );
    let rect = response.rect;
    let y = rect.bottom() - 1.0;
    if selected {
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() + 8.0, y),
                egui::pos2(rect.right() - 8.0, y),
            ],
            Stroke::new(2.0, theme::ACCENT),
        );
    } else if response.hovered() {
        ui.painter().line_segment(
            [
                egui::pos2(rect.left() + 8.0, y),
                egui::pos2(rect.right() - 8.0, y),
            ],
            Stroke::new(1.0, theme::BORDER),
        );
    }
    response
}

/// Live resource tile with value, optional progress bar and optional sparkline.
#[allow(clippy::too_many_arguments)]
pub fn stat_card(
    ui: &mut Ui,
    width: f32,
    title: &str,
    value: &str,
    detail: &str,
    fraction: Option<f32>,
    color: Color32,
    history: Option<&VecDeque<f32>>,
    fixed_max: Option<f32>,
) {
    theme::card_frame().show(ui, |ui| {
        // The card can be created inside a horizontal row, so force a vertical
        // layout for its contents.
        ui.vertical(|ui| {
            // `width` is the outer width; the frame adds 2 * (14 margin + 1 border).
            ui.set_width((width - 30.0).max(80.0));
            ui.set_min_height(112.0);

            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(7.0, 7.0), egui::Sense::hover());
                ui.painter().circle_filled(rect.center(), 3.5, color);
                ui.label(RichText::new(title).small().strong().color(theme::TEXT_FAINT));
            });
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(RichText::new(value).size(19.0).strong().color(theme::TEXT))
                    .truncate(),
            );
            ui.add(
                egui::Label::new(RichText::new(detail).small().color(theme::TEXT_DIM))
                    .truncate(),
            );
            ui.add_space(4.0);

            if let Some(fraction) = fraction {
                ui.add(
                    egui::ProgressBar::new(fraction.clamp(0.0, 1.0))
                        .desired_height(5.0)
                        .fill(color)
                        .corner_radius(CornerRadius::same(3)),
                );
            }
            if let Some(history) = history {
                ui.add_space(5.0);
                sparkline(ui, history, 28.0, color, fixed_max);
            }
        });
    });
}

/// Tiny line chart (no axes) for recent CPU/RAM samples.
pub fn sparkline(
    ui: &mut Ui,
    values: &VecDeque<f32>,
    height: f32,
    color: Color32,
    fixed_max: Option<f32>,
) {
    let width = ui.available_width().max(20.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let painter = ui.painter_at(rect);

    painter.line_segment(
        [
            egui::pos2(rect.left(), rect.bottom() - 0.5),
            egui::pos2(rect.right(), rect.bottom() - 0.5),
        ],
        Stroke::new(1.0, theme::BORDER_SOFT),
    );

    if values.len() < 2 {
        return;
    }

    let max = fixed_max.unwrap_or_else(|| values.iter().copied().fold(0.0_f32, f32::max));
    let max = if max <= 0.000_1 { 1.0 } else { max };
    let last_index = (values.len() - 1) as f32;

    let points: Vec<egui::Pos2> = values
        .iter()
        .enumerate()
        .map(|(index, &value)| {
            let x = rect.left() + rect.width() * (index as f32 / last_index);
            let normalized = (value / max).clamp(0.0, 1.0);
            let y = rect.bottom() - 2.0 - normalized * (rect.height() - 4.0);
            egui::pos2(x, y)
        })
        .collect();

    painter.add(egui::Shape::line(
        points.clone(),
        Stroke::new(4.0, color.gamma_multiply(0.14)),
    ));
    painter.add(egui::Shape::line(points.clone(), Stroke::new(1.6, color)));
    if let Some(last) = points.last() {
        painter.circle_filled(*last, 2.4, color);
    }
}
