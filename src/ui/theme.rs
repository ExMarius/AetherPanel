//! Dark theme and shared colors (Pterodactyl-like, minimal and clean).

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Theme, Visuals,
};

use crate::models::ServerStatus;

pub const BG_MAIN: Color32 = Color32::from_rgb(10, 14, 20);
pub const BG_PANEL: Color32 = Color32::from_rgb(15, 20, 28);
pub const BG_CARD: Color32 = Color32::from_rgb(21, 28, 38);
pub const BG_CARD_HOVER: Color32 = Color32::from_rgb(30, 41, 59);
pub const BG_CONSOLE: Color32 = Color32::from_rgb(7, 10, 14);
pub const BORDER: Color32 = Color32::from_rgb(34, 44, 58);
pub const ACCENT: Color32 = Color32::from_rgb(220, 38, 38);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(92, 24, 24);
pub const TEXT: Color32 = Color32::from_rgb(226, 232, 240);
pub const TEXT_DIM: Color32 = Color32::from_rgb(148, 163, 184);
pub const TEXT_FAINT: Color32 = Color32::from_rgb(100, 116, 139);
pub const GREEN: Color32 = Color32::from_rgb(34, 197, 94);
pub const AMBER: Color32 = Color32::from_rgb(245, 158, 11);
pub const ORANGE: Color32 = Color32::from_rgb(249, 115, 22);
pub const RED: Color32 = Color32::from_rgb(239, 68, 68);
pub const LOG_ERROR: Color32 = Color32::from_rgb(248, 113, 113);
pub const LOG_WARN: Color32 = Color32::from_rgb(251, 191, 36);
pub const LOG_INFO: Color32 = Color32::from_rgb(203, 213, 225);
pub const LOG_SYSTEM: Color32 = Color32::from_rgb(96, 165, 250);

pub fn status_color(status: ServerStatus) -> Color32 {
    match status {
        ServerStatus::Offline => TEXT_FAINT,
        ServerStatus::Starting => AMBER,
        ServerStatus::Online => GREEN,
        ServerStatus::Stopping => ORANGE,
    }
}

/// Install the dark theme, rounded widgets and typography.
pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(Theme::Dark);

    let mut visuals = Visuals::dark();
    visuals.panel_fill = BG_MAIN;
    visuals.window_fill = BG_PANEL;
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.extreme_bg_color = BG_CONSOLE;
    visuals.faint_bg_color = BG_CARD;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = Color32::from_rgb(185, 28, 28);
    visuals.selection.stroke = Stroke::new(1.0, TEXT);

    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.weak_bg_fill = BG_CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_DIM);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    visuals.widgets.inactive.bg_fill = BG_CARD;
    visuals.widgets.inactive.weak_bg_fill = BG_CARD;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

    visuals.widgets.hovered.bg_fill = BG_CARD_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_CARD_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.5, TEXT);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

    visuals.widgets.active.bg_fill = ACCENT_SOFT;
    visuals.widgets.active.weak_bg_fill = ACCENT_SOFT;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.5, TEXT);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);

    visuals.widgets.open.bg_fill = BG_CARD;
    visuals.widgets.open.weak_bg_fill = BG_CARD;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.open.corner_radius = CornerRadius::same(6);

    ctx.set_visuals_of(Theme::Dark, visuals);

    ctx.style_mut_of(Theme::Dark, |style| {
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 5.0);
        style.spacing.interact_size.y = 30.0;
        style.spacing.scroll.bar_width = 8.0;
        style.animation_time = 0.08;

        style.text_styles.insert(
            TextStyle::Heading,
            FontId::new(20.0, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Body,
            FontId::new(14.0, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Button,
            FontId::new(13.5, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Small,
            FontId::new(11.5, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Monospace,
            FontId::new(12.5, FontFamily::Monospace),
        );
    });
}

/// A rounded card frame used for stat tiles and panels.
pub fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(12, 10))
}

/// Size of the bundled background, in pixels (RGBA, 4 bytes per pixel, no header).
pub const BACKGROUND_WIDTH: usize = 384;
pub const BACKGROUND_HEIGHT: usize = 216;
static BACKGROUND_RGBA: &[u8] = include_bytes!("../../assets/theme/background.rgba");

/// Uploads the bundled background once. Returns None if the asset size does not match.
pub fn load_background(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    if BACKGROUND_RGBA.len() != BACKGROUND_WIDTH * BACKGROUND_HEIGHT * 4 {
        return None;
    }
    let image = egui::ColorImage::from_rgba_unmultiplied(
        [BACKGROUND_WIDTH, BACKGROUND_HEIGHT],
        BACKGROUND_RGBA,
    );
    Some(ctx.load_texture("aether-background", image, egui::TextureOptions::LINEAR))
}

/// Paints the background behind all panels, with a dark veil so text stays readable.
pub fn paint_background(ctx: &egui::Context, texture: &egui::TextureHandle) {
    let painter = ctx.layer_painter(egui::LayerId::background());
    let rect = ctx.content_rect();
    painter.image(
        texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    painter.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(10, 14, 20, 214));
}
