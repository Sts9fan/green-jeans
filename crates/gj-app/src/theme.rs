//! The app's look: soft blues and greens, rounded corners.

use eframe::egui::{self, Color32, CornerRadius, Shadow, Stroke, Vec2};

pub const INK: Color32 = Color32::from_rgb(0x23, 0x40, 0x4A);
pub const PANEL: Color32 = Color32::from_rgb(0xEC, 0xF4, 0xF7);
pub const CARD: Color32 = Color32::from_rgb(0xF7, 0xFB, 0xFC);
pub const BLUE: Color32 = Color32::from_rgb(0xD3, 0xE7, 0xF1);
pub const BLUE_DEEP: Color32 = Color32::from_rgb(0x9C, 0xCB, 0xE0);
pub const GREEN_SOFT: Color32 = Color32::from_rgb(0xCF, 0xEA, 0xDF);
pub const GREEN_MID: Color32 = Color32::from_rgb(0xA6, 0xD7, 0xC3);
pub const TEAL_LINE: Color32 = Color32::from_rgb(0x5E, 0x9C, 0xA8);
/// Labware and worktable drawing.
pub const PLATE: Color32 = Color32::from_rgb(0xB9, 0xDF, 0xCF);
pub const TIPS: Color32 = Color32::from_rgb(0xBF, 0xD8, 0xF0);

pub fn apply(ctx: &egui::Context) {
    let mut v = egui::Visuals::light();
    let r = |n: u8| CornerRadius::same(n);
    v.override_text_color = Some(INK);
    v.panel_fill = PANEL;
    v.window_fill = CARD;
    v.faint_bg_color = Color32::from_rgb(0xE2, 0xF0, 0xEC);
    v.extreme_bg_color = Color32::WHITE;
    v.text_edit_bg_color = Some(Color32::WHITE);
    v.code_bg_color = Color32::from_rgb(0xE4, 0xF0, 0xF4);
    v.hyperlink_color = TEAL_LINE;
    v.window_corner_radius = r(14);
    v.menu_corner_radius = r(10);
    v.window_stroke = Stroke::new(1.0, BLUE_DEEP);
    v.window_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(28),
    };
    v.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 12,
        spread: 0,
        color: Color32::from_black_alpha(24),
    };
    v.selection.bg_fill = BLUE_DEEP;
    v.selection.stroke = Stroke::new(1.0, INK);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = PANEL;
    w.noninteractive.weak_bg_fill = PANEL;
    w.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0xCF, 0xE1, 0xE6));
    w.noninteractive.corner_radius = r(10);
    w.noninteractive.fg_stroke = Stroke::new(1.0, INK);
    w.inactive.bg_fill = BLUE;
    w.inactive.weak_bg_fill = BLUE;
    w.inactive.bg_stroke = Stroke::NONE;
    w.inactive.corner_radius = r(10);
    w.inactive.fg_stroke = Stroke::new(1.0, INK);
    w.hovered.bg_fill = GREEN_SOFT;
    w.hovered.weak_bg_fill = GREEN_SOFT;
    w.hovered.bg_stroke = Stroke::new(1.0, TEAL_LINE);
    w.hovered.corner_radius = r(10);
    w.hovered.fg_stroke = Stroke::new(1.5, INK);
    w.active.bg_fill = GREEN_MID;
    w.active.weak_bg_fill = GREEN_MID;
    w.active.bg_stroke = Stroke::new(1.0, TEAL_LINE);
    w.active.corner_radius = r(10);
    w.active.fg_stroke = Stroke::new(1.5, INK);
    w.open.bg_fill = GREEN_SOFT;
    w.open.weak_bg_fill = GREEN_SOFT;
    w.open.corner_radius = r(10);
    w.open.fg_stroke = Stroke::new(1.0, INK);

    // Always the light look, whatever the system's setting.
    ctx.set_theme(egui::Theme::Light);
    ctx.set_visuals_of(egui::Theme::Light, v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.spacing.button_padding = Vec2::new(10.0, 5.0);
        s.spacing.menu_margin = egui::Margin::same(8);
        s.spacing.window_margin = egui::Margin::same(14);
    });
}

/// A rounded card frame for grouping things inside a panel.
pub fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(CARD)
        .corner_radius(CornerRadius::same(12))
        .stroke(Stroke::new(1.0, Color32::from_rgb(0xD3, 0xE4, 0xEA)))
        .inner_margin(egui::Margin::same(10))
}
