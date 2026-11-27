//! The window: workspace bar, method list, step list, step editor, output.

use crate::model::{self, Draft, Loaded, StepEdit};
use eframe::egui::{self, Color32, RichText};
use mm4_format::compat::Level;
use std::path::PathBuf;

const RED: Color32 = Color32::from_rgb(220, 70, 60);
const AMBER: Color32 = Color32::from_rgb(220, 160, 40);
const GREEN: Color32 = Color32::from_rgb(70, 170, 90);

pub struct GreenJeans {
    workspace_text: String,
    program_data_text: String,
    loaded: Option<Loaded>,
    draft: Option<Draft>,
    selected: Option<usize>,
    edit: Option<StepEdit>,
    output: String,
    status: String,
    default_answer: String,
    method_filter: String,
    /// Save a screenshot of the window to this file after a few frames, then close.
    screenshot: Option<PathBuf>,
    frames: u32,
}

impl GreenJeans {
    pub fn new(start: crate::Start) -> Self {
        let mut app = GreenJeans {
            workspace_text: start.workspace.clone().unwrap_or_default(),
            program_data_text: start.program_data.clone().unwrap_or_default(),
            loaded: None,
            draft: None,
            selected: None,
            edit: None,
            output: String::new(),
            status: "Open a workspace folder to begin.".into(),
            default_answer: "1".into(),
            method_filter: String::new(),
            screenshot: start.screenshot.clone(),
            frames: 0,
        };
        if start.workspace.is_some() {
            app.open_workspace();
            if let Some(m) = start.method {
                app.open_method(PathBuf::from(m));
                if let Some(i) = start.step {
                    app.select_step(i);
                }
            }
        }
        app
    }

    fn open_workspace(&mut self) {
        let folder = PathBuf::from(self.workspace_text.trim());
        let pd = self.program_data_text.trim();
        let pd = (!pd.is_empty()).then(|| PathBuf::from(pd));
        match Loaded::open(&folder, pd.as_deref()) {
            Ok(l) => {
                let bad = l.fit.iter().filter(|(_, e)| *e > 0).count();
                self.status = format!(
                    "{}: {} methods, {} won't open as they are. {} command shapes learned.",
                    l.ws.name,
                    l.fit.len(),
                    bad,
                    l.templates.commands.len()
                );
                if !l.problems.is_empty() {
                    self.status
                        .push_str(&format!(" Couldn't read: {}", l.problems.join("; ")));
                }
                self.loaded = Some(l);
                self.draft = None;
                self.selected = None;
                self.edit = None;
            }
            Err(e) => self.status = format!("Couldn't open {}: {e}", folder.display()),
        }
    }

    fn open_method(&mut self, rel: PathBuf) {
        let Some(l) = &self.loaded else { return };
        match l.method(&rel) {
            Ok(m) => {
                let findings = l.check(&m);
                self.status = format!("Opened {}", rel.display());
                self.draft = Some(Draft {
                    method: m,
                    rel,
                    dirty: false,
                    findings,
                });
                self.selected = None;
                self.edit = None;
            }
            Err(e) => self.status = format!("Couldn't open {}: {e}", rel.display()),
        }
    }

    fn recheck(&mut self) {
        if let (Some(l), Some(d)) = (&self.loaded, &mut self.draft) {
            d.findings = l.check(&d.method);
        }
    }

    fn select_step(&mut self, i: usize) {
        self.selected = Some(i);
        self.edit = self
            .draft
            .as_ref()
            .and_then(|d| d.method.steps.get(i))
            .map(|s| StepEdit::of(i, s));
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Workspace");
            ui.add(egui::TextEdit::singleline(&mut self.workspace_text).desired_width(420.0));
            if ui.button("Browse…").clicked() {
                if let Some(p) = rfd::FileDialog::new()
                    .set_title("MM4 workspace folder")
                    .pick_folder()
                {
                    self.workspace_text = p.display().to_string();
                }
            }
            ui.separator();
            ui.label("ProgramData");
            ui.add(
                egui::TextEdit::singleline(&mut self.program_data_text)
                    .desired_width(260.0)
                    .hint_text("optional"),
            );
            if ui
                .button("Browse…")
                .on_hover_text("MM4's ProgramData folder (DDX tip boxes…)")
                .clicked()
            {
                if let Some(p) = rfd::FileDialog::new()
                    .set_title("MM4 ProgramData folder")
                    .pick_folder()
                {
                    self.program_data_text = p.display().to_string();
                }
            }
            if ui.button("Open").clicked() {
                self.open_workspace();
            }
        });
    }

    fn method_list(&mut self, ui: &mut egui::Ui) {
        let Some(l) = &self.loaded else {
            ui.label("No workspace open.");
            return;
        };
        ui.heading(&l.ws.name);
        for d in &l.ws.devices {
            ui.label(RichText::new(format!("{} · {}", d.name, d.class_name)).small());
        }
        ui.separator();
        ui.add(egui::TextEdit::singleline(&mut self.method_filter).hint_text("Filter methods"));
        let filter = self.method_filter.to_lowercase();
        let current = self.draft.as_ref().map(|d| d.rel.clone());
        let mut clicked = None;
        egui::ScrollArea::vertical()
            .id_salt("methods")
            .show(ui, |ui| {
                for (rel, errors) in &l.fit {
                    let name = rel.display().to_string();
                    if !filter.is_empty() && !name.to_lowercase().contains(&filter) {
                        continue;
                    }
                    let mark = if *errors == 0 {
                        RichText::new("✓").color(GREEN)
                    } else {
                        RichText::new("✗").color(RED)
                    };
                    ui.horizontal(|ui| {
                        ui.label(mark);
                        let selected = current.as_ref() == Some(rel);
                        let label = if *errors == 0 {
                            name.clone()
                        } else {
                            format!("{name}  ({errors})")
                        };
                        if ui.selectable_label(selected, label).clicked() {
                            clicked = Some(rel.clone());
                        }
                    });
                }
            });
        if let Some(rel) = clicked {
            self.open_method(rel);
        }
    }

    fn step_list(&mut self, ui: &mut egui::Ui) {
        let (Some(l), Some(d)) = (&self.loaded, &self.draft) else {
            ui.centered_and_justified(|ui| ui.label("Pick a method on the left."));
            return;
        };
        let errors = d
            .findings
            .iter()
            .filter(|f| f.level == Level::Error)
            .count();
        ui.horizontal(|ui| {
            ui.heading(d.rel.display().to_string());
            if d.dirty {
                ui.label(RichText::new("• edited").color(AMBER));
            }
        });
        if !d.method.description.is_empty() {
            ui.label(&d.method.description);
        }
        if errors == 0 {
            ui.label(RichText::new("MM4 should open this method in this workspace.").color(GREEN));
        } else {
            ui.label(
                RichText::new(format!(
                    "{errors} problem(s) would stop MM4 opening or running it."
                ))
                .color(RED),
            );
        }
        for f in d.findings_at(None) {
            let c = if f.level == Level::Error { RED } else { AMBER };
            ui.label(
                RichText::new(format!("layout · {}: {}", f.what, f.message))
                    .color(c)
                    .small(),
            );
        }
        ui.separator();
        let indents = model::indents(&d.method);
        let mut clicked = None;
        egui::ScrollArea::vertical()
            .id_salt("steps")
            .show(ui, |ui| {
                for (i, s) in d.method.steps.iter().enumerate() {
                    let worst = d.worst_at(i);
                    let mut text = format!(
                        "{:>4}  {}{}   · {}",
                        i,
                        "    ".repeat(indents.get(i).copied().unwrap_or(0)),
                        s.command_name,
                        l.device_name(s)
                    );
                    if !s.enabled {
                        text.push_str("  (disabled)");
                    }
                    let mut rt = RichText::new(text).monospace();
                    rt = match (worst, s.enabled) {
                        (Some(Level::Error), _) => rt.color(RED),
                        (Some(Level::Warning), _) => rt.color(AMBER),
                        (_, false) => rt.weak(),
                        _ => rt,
                    };
                    if ui.selectable_label(self.selected == Some(i), rt).clicked() {
                        clicked = Some(i);
                    }
                }
            });
        if let Some(i) = clicked {
            self.select_step(i);
        }
    }

    fn step_editor(&mut self, ui: &mut egui::Ui) {
        let Some(d) = &self.draft else { return };
        let Some(i) = self.selected else {
            ui.label("Pick a step to see and change it.");
            return;
        };
        let Some(s) = d.method.steps.get(i) else {
            return;
        };
        let device = self
            .loaded
            .as_ref()
            .map(|l| l.device_name(s))
            .unwrap_or_default();
        ui.heading(format!("[{i}] {}", s.command_name));
        ui.label(format!("Device: {device}"));
        for f in d.findings_at(Some(i)) {
            let c = if f.level == Level::Error { RED } else { AMBER };
            ui.label(RichText::new(format!("{}: {}", f.what, f.message)).color(c));
            if !f.available.is_empty() {
                ui.label(RichText::new(format!("available: {}", f.available.join(", "))).small());
            }
        }
        let mut enabled = s.enabled;
        let mut toggled = false;
        if ui.checkbox(&mut enabled, "Enabled").changed() {
            toggled = true;
        }
        ui.separator();
        let mut apply = false;
        let mut remove = false;
        if let Some(edit) = &mut self.edit {
            egui::ScrollArea::vertical()
                .id_salt("params")
                .max_height(ui.available_height() - 80.0)
                .show(ui, |ui| {
                    egui::Grid::new("params")
                        .num_columns(3)
                        .striped(true)
                        .show(ui, |ui| {
                            for (key, ty, text) in &mut edit.fields {
                                ui.label(key.as_str());
                                ui.label(RichText::new(ty.as_str()).small().weak());
                                ui.add(egui::TextEdit::singleline(text).desired_width(220.0));
                                ui.end_row();
                            }
                        });
                    if edit.wells > 0 {
                        ui.label(
                            RichText::new(format!(
                                "+ {} per-well values (kept as they are)",
                                edit.wells
                            ))
                            .small(),
                        );
                    }
                });
            if let Some(e) = &edit.error {
                ui.label(RichText::new(e).color(RED));
            }
            ui.horizontal(|ui| {
                apply = ui.button("Apply changes").clicked();
                remove = ui.button("Remove step").clicked();
            });
        }
        if toggled {
            if let Some(d) = &mut self.draft {
                if let Some(s) = d.method.steps.get_mut(i) {
                    s.enabled = enabled;
                    d.dirty = true;
                }
            }
            self.recheck();
        }
        if apply {
            let result = match (&self.edit, &mut self.draft) {
                (Some(edit), Some(d)) => d.method.steps.get_mut(edit.step).map(|s| edit.apply(s)),
                _ => None,
            };
            match result {
                Some(Ok(true)) => {
                    if let Some(d) = &mut self.draft {
                        d.dirty = true;
                    }
                    self.recheck();
                    self.select_step(i);
                    self.status = format!("Step {i} changed.");
                }
                Some(Ok(false)) => self.status = "Nothing changed.".into(),
                Some(Err(e)) => {
                    if let Some(edit) = &mut self.edit {
                        edit.error = Some(e);
                    }
                }
                None => {}
            }
        }
        if remove {
            if let Some(d) = &mut self.draft {
                if i < d.method.steps.len() {
                    let gone = d.method.steps.remove(i);
                    d.dirty = true;
                    self.status = format!(
                        "Removed step {i} ({}); later steps moved up one.",
                        gone.command_name
                    );
                }
            }
            self.selected = None;
            self.edit = None;
            self.recheck();
        }
    }

    fn actions(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let have = self.draft.is_some() && self.loaded.is_some();
            if ui.add_enabled(have, egui::Button::new("Check")).clicked() {
                self.recheck();
                if let Some(d) = &self.draft {
                    let mut out = String::new();
                    for f in &d.findings {
                        let at = f
                            .step
                            .map(|s| format!("step {s}"))
                            .unwrap_or_else(|| "layout".into());
                        out.push_str(&format!("{:?} ({at}) {}: {}\n", f.level, f.what, f.message));
                    }
                    if out.is_empty() {
                        out = "No problems found.\n".into();
                    }
                    self.output = out;
                }
            }
            if ui
                .add_enabled(have, egui::Button::new("Simulate"))
                .clicked()
            {
                if let (Some(l), Some(d)) = (&self.loaded, &self.draft) {
                    self.output = l.simulate(&d.method, &self.default_answer);
                }
            }
            ui.label("Answer prompts with");
            ui.add(egui::TextEdit::singleline(&mut self.default_answer).desired_width(60.0));
            ui.separator();
            if ui
                .add_enabled(have, egui::Button::new("Save as…"))
                .clicked()
            {
                self.save_as();
            }
            ui.separator();
            ui.label(RichText::new(&self.status).small());
        });
    }

    fn save_as(&mut self) {
        let (Some(l), Some(d)) = (&self.loaded, &mut self.draft) else {
            return;
        };
        let methods = l.ws.folder.join("Methods");
        let stem = d
            .rel
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "method".into());
        let Some(target) = rfd::FileDialog::new()
            .set_title("Save method")
            .set_directory(methods.join(d.rel.parent().unwrap_or(std::path::Path::new(""))))
            .set_file_name(format!("{stem} gj.met"))
            .add_filter("MM4 method", &["met"])
            .save_file()
        else {
            return;
        };
        match model::save(&d.method, &target) {
            Ok(()) => {
                d.dirty = false;
                self.status = format!("Saved {}", target.display());
            }
            Err(e) => self.status = format!("Not saved: {e}"),
        }
    }
}

/// Write an image as a 24-bit BMP (no extra crates needed).
fn write_bmp(path: &std::path::Path, image: &egui::ColorImage) -> std::io::Result<()> {
    let [w, h] = image.size;
    let row = (w * 3).div_ceil(4) * 4;
    let size = 54 + row * h;
    let mut out = Vec::with_capacity(size);
    let u32le = |v: usize| u32::try_from(v).unwrap_or(0).to_le_bytes();
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&u32le(size));
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&u32le(54));
    out.extend_from_slice(&u32le(40));
    out.extend_from_slice(&u32le(w));
    out.extend_from_slice(&u32le(h));
    out.extend_from_slice(&[1, 0, 24, 0]);
    out.extend_from_slice(&[0; 24]);
    for y in (0..h).rev() {
        for x in 0..w {
            let c = image
                .pixels
                .get(y * w + x)
                .copied()
                .unwrap_or(Color32::BLACK);
            out.extend_from_slice(&[c.b(), c.g(), c.r()]);
        }
        out.resize(out.len() + (row - w * 3), 0);
    }
    std::fs::write(path, out)
}

impl eframe::App for GreenJeans {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if let Some(path) = self.screenshot.clone() {
            self.frames += 1;
            ui.ctx().request_repaint();
            if self.frames == 15 {
                let ctx = ui.ctx().clone();
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Screenshot(
                        egui::ScreenshotCallback::new(move |image| {
                            let _ = write_bmp(&path, &image);
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }),
                    ));
            }
        }
        egui::Panel::top("workspace").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            ui.add_space(4.0);
        });
        egui::Panel::bottom("output")
            .resizable(true)
            .default_size(180.0)
            .show(ui, |ui| {
                self.actions(ui);
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("output")
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(&self.output).monospace()).wrap());
                    });
            });
        egui::Panel::left("methods")
            .resizable(true)
            .default_size(300.0)
            .show(ui, |ui| {
                self.method_list(ui);
            });
        egui::Panel::right("step")
            .resizable(true)
            .default_size(420.0)
            .show(ui, |ui| {
                self.step_editor(ui);
            });
        egui::CentralPanel::default().show(ui, |ui| {
            self.step_list(ui);
        });
    }
}
