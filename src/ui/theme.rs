//! Dark theme and shared colors (Pterodactyl-like, minimal and clean).

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, RichText, Stroke, TextStyle, Theme, Visuals,
};

use crate::models::ServerStatus;

pub const BG_MAIN: Color32 = Color32::from_rgb(26, 17, 19);
pub const BG_PANEL: Color32 = Color32::from_rgb(18, 11, 13);
pub const BG_CARD: Color32 = Color32::from_rgb(41, 26, 29);
pub const BG_CARD_HOVER: Color32 = Color32::from_rgb(58, 36, 41);
pub const BG_CONSOLE: Color32 = Color32::from_rgb(13, 8, 9);
pub const BORDER: Color32 = Color32::from_rgb(74, 42, 48);
pub const ACCENT: Color32 = Color32::from_rgb(229, 56, 59);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(92, 24, 26);
pub const TEXT: Color32 = Color32::from_rgb(244, 234, 234);
pub const TEXT_DIM: Color32 = Color32::from_rgb(184, 154, 157);
pub const TEXT_FAINT: Color32 = Color32::from_rgb(140, 112, 116);
pub const GREEN: Color32 = Color32::from_rgb(34, 197, 94);
pub const AMBER: Color32 = Color32::from_rgb(245, 158, 11);
pub const ORANGE: Color32 = Color32::from_rgb(249, 115, 22);
pub const RED: Color32 = Color32::from_rgb(239, 68, 68);
pub const LOG_ERROR: Color32 = Color32::from_rgb(248, 113, 113);
pub const LOG_WARN: Color32 = Color32::from_rgb(251, 191, 36);
pub const LOG_INFO: Color32 = Color32::from_rgb(203, 213, 225);
pub const LOG_SYSTEM: Color32 = Color32::from_rgb(96, 165, 250);
/// Redstone glow and wire colors, shared by every page.
pub const RED_HI: Color32 = Color32::from_rgb(255, 93, 97);
pub const RED_GLOW: Color32 = Color32::from_rgb(229, 56, 59);
pub const RED_DIM: Color32 = Color32::from_rgb(90, 50, 57);
/// Sidebar fill (mockup: rgba(16,9,11,.96)).
pub fn sidebar_bg() -> Color32 {
    Color32::from_rgba_unmultiplied(16, 9, 11, 246)
}

/// Glassy card fill used by the shared empty-state card.
pub fn card_glass() -> Color32 {
    Color32::from_rgba_unmultiplied(31, 18, 21, 236)
}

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

/// Paints the block background behind all panels, with a dark red veil and
/// a faint redstone glow in the upper right corner.
pub fn paint_background(ctx: &egui::Context, texture: &egui::TextureHandle) {
    let painter = ctx.layer_painter(egui::LayerId::background());
    let rect = ctx.content_rect();
    painter.image(
        texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    painter.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(19, 9, 11, 210));
    let glow = egui::Rect::from_min_max(
        egui::pos2(rect.right() - rect.width() * 0.55, rect.top()),
        egui::pos2(rect.right(), rect.top() + rect.height() * 0.45),
    );
    painter.rect_filled(glow, 0.0, Color32::from_rgba_unmultiplied(229, 56, 59, 12));
}

/// Shared primary action button: red, strong label, fixed minimum size.
pub fn primary_button(
    ui: &mut egui::Ui,
    label: RichText,
    min_size: egui::Vec2,
) -> bool {
    ui.add(
        egui::Button::new(
            label.color(Color32::WHITE),
        )
        .fill(ACCENT)
        .min_size(min_size),
    )
    .clicked()
}

/// Shared secondary action button: dark card fill with a visible border.
pub fn secondary_button(
    ui: &mut egui::Ui,
    label: RichText,
    min_size: egui::Vec2,
) -> bool {
    ui.add(
        egui::Button::new(label.color(TEXT))
            .fill(BG_CARD)
            .min_size(min_size),
    )
    .clicked()
}

/// Shared destructive action button.
pub fn danger_button(
    ui: &mut egui::Ui,
    label: RichText,
    min_size: egui::Vec2,
) -> bool {
    ui.add(
        egui::Button::new(label.color(LOG_ERROR))
            .fill(Color32::from_rgba_unmultiplied(239, 68, 68, 30))
            .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(239, 68, 68, 110)))
            .min_size(min_size),
    )
    .clicked()
}

/// Small, borderless button used inside rows and card headers.
pub fn ghost_button(ui: &mut egui::Ui, label: RichText) -> bool {
    ui.add(egui::Button::new(label.color(TEXT_DIM)).frame(false))
        .clicked()
}

/// Compact toolbar button (28 px high) so every page's top row lines up.
/// Returns the response, so callers can add hover texts.
pub fn small_primary_button(ui: &mut egui::Ui, label: RichText, enabled: bool) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(label.small().strong().color(Color32::WHITE))
            .fill(ACCENT)
            .min_size(egui::vec2(0.0, 28.0)),
    )
}

/// Compact secondary toolbar button.
pub fn small_secondary_button(ui: &mut egui::Ui, label: RichText, enabled: bool) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(label.small().color(TEXT))
            .fill(BG_CARD)
            .min_size(egui::vec2(0.0, 28.0)),
    )
}

/// Compact destructive toolbar button.
pub fn small_danger_button(ui: &mut egui::Ui, label: RichText, enabled: bool) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(label.small().color(LOG_ERROR))
            .fill(Color32::from_rgba_unmultiplied(239, 68, 68, 30))
            .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(239, 68, 68, 110)))
            .min_size(egui::vec2(0.0, 28.0)),
    )
}

/// Compact borderless button for row actions.
pub fn small_ghost_button(ui: &mut egui::Ui, label: RichText, enabled: bool) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(label.small().color(TEXT_DIM))
            .frame(false)
            .min_size(egui::vec2(0.0, 28.0)),
    )
}

/// The first row of every server tab, Pterodactyl-style: the page title and
/// one short explanation on the left, the page actions pinned on the right,
/// all at the same height on every tab. `actions` runs right-to-left, so
/// add the most important action last (it ends up leftmost of the group).
pub fn tab_toolbar(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: &str,
    actions: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_max_width((ui.available_width() - 340.0).max(220.0));
            ui.label(RichText::new(title).size(16.0).strong().color(TEXT));
            if !subtitle.is_empty() {
                ui.add(egui::Label::new(RichText::new(subtitle).small().color(TEXT_DIM)).wrap());
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions);
    });
    ui.add_space(10.0);
}

/// Compact pill used for counts, names and short states.
pub fn chip(ui: &mut egui::Ui, text: &str, accent: bool) {
    let fill = if accent { ACCENT_SOFT } else { BG_CARD_HOVER };
    let stroke = if accent {
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(229, 56, 59, 110))
    } else {
        Stroke::new(1.0, BORDER)
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(5))
        .inner_margin(egui::Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .small()
                    .color(if accent { RED_HI } else { TEXT_DIM }),
            );
        });
}

/// Section caption above a list or a card, e.g. `SERVERELE MELE   [3]`.
pub fn section_label(ui: &mut egui::Ui, text: &str, count: Option<usize>) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(text.to_uppercase())
                .small()
                .strong()
                .color(TEXT_FAINT),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(count) = count {
                chip(ui, &count.to_string(), false);
            }
        });
    });
}

/// Romanian display label for a status. Display only: the English
/// `ServerStatus::label()` strings are also used as protocol values
/// in the remote code, so they must not be changed there.
pub fn status_label_ro(status: ServerStatus) -> &'static str {
    match status {
        ServerStatus::Offline => "Oprit",
        ServerStatus::Starting => "Pornire",
        ServerStatus::Online => "Online",
        ServerStatus::Stopping => "Se oprește",
    }
}

/// Status pill shared by the menu, server header and tables.
pub fn status_badge(ui: &mut egui::Ui, status: ServerStatus) {
    let color = status_color(status);
    egui::Frame::new()
        .fill(color.gamma_multiply(0.14))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.45)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(9, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(egui::vec2(7.0, 7.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 3.5, color);
                ui.label(RichText::new(status_label_ro(status)).small().strong().color(color));
            });
        });
}

/// Voxel cube mark with a glowing redstone edge, drawn with primitive shapes.
pub fn logo(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    let r = size * 0.43;
    let top = egui::pos2(c.x, c.y - r);
    let right = egui::pos2(c.x + r * 0.88, c.y - r * 0.5);
    let bottom_right = egui::pos2(c.x + r * 0.88, c.y + r * 0.5);
    let bottom = egui::pos2(c.x, c.y + r);
    let left = egui::pos2(c.x - r * 0.88, c.y + r * 0.5);
    let top_left = egui::pos2(c.x - r * 0.88, c.y - r * 0.5);
    let edge = Stroke::new(1.4, ACCENT);
    for [a, b] in [
        [top, right],
        [right, bottom_right],
        [bottom_right, bottom],
        [bottom, left],
        [left, top_left],
        [top_left, top],
        [top, c],
        [left, c],
        [bottom, c],
    ] {
        p.line_segment([a, b], edge);
    }
    p.line_segment([c, right], Stroke::new(2.0, RED_HI));
    p.circle_filled(c, size * 0.075, RED_HI);
}

/// One glowing redstone node (rotated square suggested by a small square + halo).
fn redstone_node(ui: &mut egui::Ui, powered: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(9.0, 9.0), egui::Sense::hover());
    let p = ui.painter();
    let color = if powered { RED_HI } else { RED_DIM };
    if powered {
        p.circle_filled(rect.center(), 7.0, Color32::from_rgba_unmultiplied(229, 56, 59, 42));
    }
    p.rect_filled(
        rect.shrink(1.0),
        CornerRadius::same(1),
        color,
    );
}

/// A stretch of redstone wire between two nodes.
fn redstone_wire(ui: &mut egui::Ui, powered: bool) {
    let available = ui.available_width();
    // Leave room for the remaining labels and nodes of the chain.
    let width = (available - 380.0).clamp(16.0, 120.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 8.0), egui::Sense::hover());
    let y = rect.center().y;
    let p = ui.painter();
    if powered {
        p.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            Stroke::new(4.0, Color32::from_rgba_unmultiplied(229, 56, 59, 35)),
        );
        p.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            Stroke::new(1.6, RED_HI),
        );
    } else {
        p.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            Stroke::new(1.4, RED_DIM),
        );
    }
}

/// The signature state chain: Server -> Listă -> Jucători.
pub fn fir(ui: &mut egui::Ui, server: &str, list: &str, players: &str, powered: bool) {
    ui.horizontal(|ui| {
        redstone_node(ui, true);
        ui.label(
            RichText::new(format!("Server · {server}"))
                .small()
                .strong()
                .color(TEXT),
        );
        redstone_wire(ui, powered);
        redstone_node(ui, powered);
        ui.label(
            RichText::new(format!("Listă · {list}"))
                .small()
                .strong()
                .color(if powered { TEXT } else { TEXT_FAINT }),
        );
        redstone_wire(ui, powered);
        redstone_node(ui, powered);
        ui.label(
            RichText::new(format!("Jucători · {players}"))
                .small()
                .strong()
                .color(if powered { TEXT } else { TEXT_FAINT }),
        );
    });
}

/// Stat card used on the dashboard and server pages.
pub fn stat_card(
    ui: &mut egui::Ui,
    title: &str,
    value: &str,
    fraction: Option<f32>,
    color: Color32,
    width: f32,
) {
    card_frame().show(ui, |ui| {
        ui.set_width(width);
        ui.set_min_height(64.0);
        ui.label(RichText::new(title.to_uppercase()).small().strong().color(TEXT_FAINT));
        ui.add(egui::Label::new(RichText::new(value).strong().color(TEXT)).truncate());
        match fraction {
            Some(fraction) => {
                ui.add_space(2.0);
                ui.add(egui::ProgressBar::new(fraction.clamp(0.0, 1.0)).desired_height(5.0).fill(color));
            }
            None => {
                ui.add_space(7.0);
            }
        }
    });
}

/// Centered informational card for empty screens, shared by all pages.
pub fn empty_card(ui: &mut egui::Ui, width: f32, content: impl FnOnce(&mut egui::Ui)) {
    ui.centered_and_justified(|ui| {
        egui::Frame::new()
            .fill(card_glass())
            .stroke(Stroke::new(1.0, BORDER))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(egui::Margin::symmetric(30, 26))
            .show(ui, |ui| {
                ui.set_width(width);
                content(ui);
            });
    });
}
