//! The worktable drawn to scale: every location of the chosen worktable,
//! with the labware the method's layout puts there.

use crate::theme;
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, Vec2};
use mm4_format::compat::Placement;
use mm4_format::Workspace;

/// `text`, shortened with "…" to fit `width` in `font`.
fn fit(painter: &egui::Painter, text: &str, font: &FontId, width: f32) -> String {
    let w = |t: &str| {
        painter
            .layout_no_wrap(t.to_owned(), font.clone(), Color32::BLACK)
            .size()
            .x
    };
    if w(text) <= width {
        return text.to_owned();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let t: String = chars.iter().collect::<String>() + "…";
        if w(&t) <= width {
            return t;
        }
    }
    String::new()
}

/// What the view remembers between frames.
#[derive(Default)]
pub struct View {
    /// `Device.Table`, e.g. `Lynx.Left`.
    pub table: String,
    /// Draw with +Y towards the bottom of the screen.
    pub y_down: bool,
}

/// Draw it. `selected` is the layout label picked (click a plate to pick it,
/// click empty space to clear); steps using it are marked in the step list.
pub fn show(
    ui: &mut egui::Ui,
    view: &mut View,
    ws: &Workspace,
    places: &[Placement],
    selected: &mut Option<String>,
) {
    if ws.worktables.is_empty() {
        ui.label("This workspace has no worktable files.");
        return;
    }
    if !ws.worktables.iter().any(|w| w.name == view.table) {
        // The method's own worktable first, else the first one.
        view.table = places
            .first()
            .map(|p| format!("{}.{}", p.device, p.table))
            .filter(|t| ws.worktables.iter().any(|w| &w.name == t))
            .unwrap_or_else(|| ws.worktables[0].name.clone());
    }
    ui.horizontal(|ui| {
        ui.label("Worktable");
        egui::ComboBox::from_id_salt("wt-table")
            .selected_text(view.table.as_str())
            .show_ui(ui, |ui| {
                for w in &ws.worktables {
                    ui.selectable_value(&mut view.table, w.name.clone(), w.name.as_str());
                }
            });
        ui.checkbox(&mut view.y_down, "+Y down")
            .on_hover_text("Which way the worktable's Y axis runs on screen");
        let n = places
            .iter()
            .filter(|p| format!("{}.{}", p.device, p.table) == view.table)
            .count();
        ui.label(egui::RichText::new(format!("{n} labware placed")).weak());
        if let Some(s) = selected {
            ui.label(egui::RichText::new(format!("◆ {s}: its steps are marked")).strong());
        }
    });
    let Some(table) = ws.worktables.iter().find(|w| w.name == view.table) else {
        return;
    };
    let here: Vec<&Placement> = places
        .iter()
        .filter(|p| format!("{}.{}", p.device, p.table) == view.table)
        .collect();

    // Bounds of every location, in mm.
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for l in &table.locations {
        x0 = x0.min(l.x);
        y0 = y0.min(l.y);
        x1 = x1.max(l.x + l.length.max(1.0));
        y1 = y1.max(l.y + l.width.max(1.0));
    }
    if x0 > x1 {
        ui.label("No locations.");
        return;
    }
    let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click());
    let area = resp.rect.shrink(16.0);
    painter.rect_filled(resp.rect, CornerRadius::same(14), theme::CARD);
    let scale = ((area.width() as f64) / (x1 - x0)).min((area.height() as f64) / (y1 - y0));
    let to_screen = |x: f64, y: f64| {
        let sx = area.left() + ((x - x0) * scale) as f32;
        let sy = if view.y_down {
            area.top() + ((y - y0) * scale) as f32
        } else {
            area.top() + ((y1 - y) * scale) as f32
        };
        Pos2::new(sx, sy)
    };
    let mut clicked_label = None;
    let pointer = resp.hover_pos();
    for l in &table.locations {
        let a = to_screen(l.x, l.y);
        let b = to_screen(l.x + l.length, l.y + l.width);
        let rect = Rect::from_two_pos(a, b).shrink(2.0);
        let stack: Vec<&&Placement> = here.iter().filter(|p| p.location == l.name).collect();
        let top = stack.last();
        let fill = match top {
            None if l.is_waste => Color32::from_rgb(0xDD, 0xE8, 0xE4),
            None => Color32::WHITE,
            Some(p) => {
                let c = p.category.to_ascii_lowercase();
                if c.contains("tip") {
                    theme::TIPS
                } else if c.contains("waste") {
                    Color32::from_rgb(0xD5, 0xDE, 0xDA)
                } else {
                    theme::PLATE
                }
            }
        };
        let picked = top.is_some_and(|p| selected.as_deref() == Some(p.label.as_str()));
        let unknown = stack.iter().any(|p| !p.known);
        let stroke = if picked {
            Stroke::new(3.0, theme::INK)
        } else if unknown {
            Stroke::new(2.0, Color32::from_rgb(200, 70, 70))
        } else {
            Stroke::new(1.0, Color32::from_rgb(0xB8, 0xD2, 0xDA))
        };
        painter.rect(
            rect,
            CornerRadius::same(8),
            fill,
            stroke,
            egui::StrokeKind::Inside,
        );
        let small = FontId::proportional((rect.height() * 0.16).clamp(8.0, 12.0));
        let room = rect.width() - 8.0;
        painter.text(
            rect.left_top() + Vec2::new(5.0, 3.0),
            Align2::LEFT_TOP,
            &l.name,
            small.clone(),
            Color32::from_rgb(0x6A, 0x86, 0x8F),
        );
        if let Some(p) = top {
            let big = FontId::proportional((rect.height() * 0.2).clamp(9.0, 15.0));
            painter.text(
                rect.center() - Vec2::new(0.0, 4.0),
                Align2::CENTER_CENTER,
                if p.label.is_empty() {
                    &p.labware
                } else {
                    &p.label
                },
                big,
                theme::INK,
            );
            painter.text(
                rect.center_bottom() - Vec2::new(0.0, 4.0),
                Align2::CENTER_BOTTOM,
                fit(
                    &painter,
                    &if stack.len() > 1 {
                        format!("{} ×{}", p.labware, stack.len())
                    } else {
                        p.labware.clone()
                    },
                    &small,
                    room,
                ),
                small,
                Color32::from_rgb(0x4E, 0x6C, 0x75),
            );
        } else if l.is_waste {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                fit(
                    &painter,
                    l.waste_name.as_deref().unwrap_or("waste"),
                    &small,
                    room,
                ),
                small,
                Color32::from_rgb(0x6A, 0x86, 0x8F),
            );
        }
        if pointer.is_some_and(|p| rect.contains(p)) {
            let mut tip = format!(
                "{}  (x {:.1}, y {:.1}, z {:.1}; {:.1} × {:.1} mm)",
                l.name, l.x, l.y, l.z, l.length, l.width
            );
            for p in stack.iter().rev() {
                tip.push_str(&format!(
                    "\n{}{} — {} [{}]{}",
                    if p.level > 0 { "  on top: " } else { "" },
                    p.label,
                    p.labware,
                    p.category,
                    if p.known {
                        ""
                    } else {
                        "  ✗ not defined here"
                    }
                ));
            }
            resp.clone().on_hover_text_at_pointer(tip);
            if resp.clicked() {
                clicked_label = Some(top.map(|p| p.label.clone()));
            }
        }
    }
    if resp.clicked() {
        *selected = clicked_label.flatten();
    }
}
