//! The Lynx builder: see and change a workspace's instrument configuration
//! (Lynx.config and the other device configs). Changes are made in a
//! workspace copy gj made (or a new one), never in your own workspace.

use crate::model::Loaded;
use crate::theme;
use eframe::egui::{self, RichText};
use mm4_format::instrument::Component;
use std::path::PathBuf;

#[derive(Default)]
pub struct Builder {
    pub device: String,
    pub selected: Option<String>,
    /// Edited setting values for the selected component: (tag, value).
    pub edits: Vec<(String, String)>,
    /// The component (and workspace) `edits` were read from.
    pub edits_for: Option<(PathBuf, String)>,
    pub filter: String,
    pub confirm_remove: bool,
    /// Heads/tools found near the workspace to add: (config file, kind, name).
    pub sources: Vec<(PathBuf, String, String)>,
    pub sources_for: Option<PathBuf>,
    pub add_pick: Option<usize>,
    pub add_as: String,
}

/// What the builder asks the app to do (in a workspace copy).
pub enum Action {
    Change {
        device: String,
        component: String,
        changes: Vec<(String, String)>,
    },
    Remove {
        device: String,
        component: String,
    },
    Add {
        device: String,
        from: PathBuf,
        /// NAME or NAME=NEWNAME.
        spec: String,
    },
}

fn enabled(c: &Component) -> bool {
    !c.settings
        .iter()
        .any(|(k, v)| k == "Enabled" && v.eq_ignore_ascii_case("false"))
}

impl Builder {
    pub fn ui(&mut self, ui: &mut egui::Ui, l: &Loaded) -> Option<Action> {
        let mut action = None;
        let devices: Vec<&String> = l.inst.components.keys().collect();
        if devices.is_empty() {
            ui.label("This workspace has no device configuration files.");
            return None;
        }
        if !l.inst.components.contains_key(&self.device) {
            let first_time = self.device.is_empty();
            self.device = if l.inst.components.contains_key("Lynx") {
                "Lynx".into()
            } else {
                devices[0].clone()
            };
            if !first_time {
                self.selected = None;
            }
        }
        if self.sources_for.as_ref() != Some(&l.ws.folder) {
            let folders: Vec<PathBuf> =
                l.ws.folder
                    .ancestors()
                    .skip(1)
                    .take(2)
                    .map(std::path::Path::to_path_buf)
                    .collect();
            self.sources = mm4_format::edit::find_tools(&folders, &self.device)
                .into_iter()
                .filter(|(f, _, _)| !f.starts_with(&l.ws.folder))
                .collect();
            self.sources_for = Some(l.ws.folder.clone());
            self.add_pick = None;
        }
        let comps = l
            .inst
            .components
            .get(&self.device)
            .cloned()
            .unwrap_or_default();
        // Read the picked component's settings afresh when it (or the workspace) changes.
        if let Some(n) = &self.selected {
            let key = (l.ws.folder.clone(), n.clone());
            if self.edits_for.as_ref() != Some(&key) {
                self.edits = comps
                    .iter()
                    .find(|c| &c.name == n)
                    .map(|c| c.settings.clone())
                    .unwrap_or_default();
                self.edits_for = Some(key);
                self.confirm_remove = false;
            }
        }
        let made_by_gj = l.ws.folder.join("gj-changes.txt").is_file();

        ui.horizontal(|ui| {
            ui.heading("Lynx builder");
            egui::ComboBox::from_id_salt("lynx-device")
                .selected_text(format!("{}.config", self.device))
                .show_ui(ui, |ui| {
                    for d in &devices {
                        if ui
                            .selectable_label(&self.device == *d, format!("{d}.config"))
                            .clicked()
                        {
                            self.device = (*d).clone();
                            self.selected = None;
                            self.sources_for = None;
                        }
                    }
                });
            ui.label(
                RichText::new(if made_by_gj {
                    "Changes are made in this copy (gj made it)."
                } else {
                    "Changes make a copy of this workspace; yours isn't changed."
                })
                .weak(),
            );
        });
        ui.add_space(6.0);

        egui::Panel::left("lynx-components")
            .resizable(true)
            .default_size(300.0)
            .show(ui, |ui| {
                ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filter"));
                egui::ScrollArea::vertical()
                    .id_salt("lynx-list")
                    .show(ui, |ui| {
                        let mut kinds: Vec<&str> = comps.iter().map(|c| c.kind.as_str()).collect();
                        kinds.dedup();
                        let mut seen = Vec::new();
                        for k in kinds {
                            if seen.contains(&k) {
                                continue;
                            }
                            seen.push(k);
                            ui.label(RichText::new(k).small().strong());
                            for c in comps.iter().filter(|c| c.kind == k) {
                                if !self.filter.is_empty()
                                    && !c.name.to_lowercase().contains(&self.filter.to_lowercase())
                                {
                                    continue;
                                }
                                let dot = if enabled(c) { "●" } else { "○" };
                                let text = RichText::new(format!("{dot} {}", c.name)).color(
                                    if enabled(c) {
                                        theme::INK
                                    } else {
                                        egui::Color32::GRAY
                                    },
                                );
                                if ui
                                    .selectable_label(self.selected.as_ref() == Some(&c.name), text)
                                    .clicked()
                                {
                                    self.selected = Some(c.name.clone());
                                    self.edits = c.settings.clone();
                                    self.confirm_remove = false;
                                }
                            }
                        }
                    });
            });

        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(c) = self
                .selected
                .as_ref()
                .and_then(|n| comps.iter().find(|c| &c.name == n))
            {
                theme::card().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.heading(&c.name);
                        ui.label(RichText::new(&c.kind).weak());
                        ui.label(if enabled(c) { "enabled" } else { "disabled" });
                    });
                    let counts = |tag: &str| c.settings.iter().filter(|(k, _)| k == tag).count();
                    egui::ScrollArea::vertical()
                        .id_salt("lynx-settings")
                        .max_height((ui.available_height() - 200.0).max(240.0))
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            egui::Grid::new("lynx-grid").num_columns(2).striped(true).show(ui, |ui| {
                                for (i, (k, v)) in self.edits.iter_mut().enumerate() {
                                    let original = c.settings.get(i).map(|(_, v)| v.as_str());
                                    let changed = original != Some(v.as_str());
                                    ui.label(if changed {
                                        RichText::new(k.as_str()).strong().color(theme::TEAL_LINE)
                                    } else {
                                        RichText::new(k.as_str())
                                    });
                                    if counts(k) == 1 {
                                        let is_bool = original
                                            .is_some_and(|o| o.eq_ignore_ascii_case("true") || o.eq_ignore_ascii_case("false"));
                                        if is_bool {
                                            let mut on = v.eq_ignore_ascii_case("true");
                                            if ui.checkbox(&mut on, "").changed() {
                                                *v = if on { "true" } else { "false" }.into();
                                            }
                                        } else {
                                            ui.add(egui::TextEdit::singleline(v).desired_width(320.0));
                                        }
                                    } else {
                                        ui.label(RichText::new(v.as_str()).weak())
                                            .on_hover_text("This setting repeats in the component; change it in the file");
                                    }
                                    ui.end_row();
                                }
                            });
                        });
                    let changes: Vec<(String, String)> = self
                        .edits
                        .iter()
                        .zip(&c.settings)
                        .filter(|((_, a), (_, b))| a != b)
                        .map(|((k, v), _)| (k.clone(), v.clone()))
                        .collect();
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                !changes.is_empty(),
                                egui::Button::new(format!("Save {} change(s)", changes.len())),
                            )
                            .clicked()
                        {
                            action = Some(Action::Change {
                                device: self.device.clone(),
                                component: c.name.clone(),
                                changes: changes.clone(),
                            });
                        }
                        if !changes.is_empty() && ui.button("Undo edits").clicked() {
                            self.edits = c.settings.clone();
                        }
                        let toggle = if enabled(c) { "Disable" } else { "Enable" };
                        if c.settings.iter().filter(|(k, _)| k == "Enabled").count() == 1
                            && ui.button(toggle).clicked()
                        {
                            action = Some(Action::Change {
                                device: self.device.clone(),
                                component: c.name.clone(),
                                changes: vec![(
                                    "Enabled".into(),
                                    if enabled(c) { "false" } else { "true" }.into(),
                                )],
                            });
                        }
                        ui.checkbox(&mut self.confirm_remove, "");
                        if ui
                            .add_enabled(self.confirm_remove, egui::Button::new("Remove"))
                            .on_hover_text("Tick the box first")
                            .clicked()
                        {
                            action = Some(Action::Remove {
                                device: self.device.clone(),
                                component: c.name.clone(),
                            });
                        }
                    });
                });
            } else {
                ui.label("Pick a component on the left to see and change its settings.");
            }
            ui.add_space(10.0);
            theme::card().show(ui, |ui| {
                ui.label(RichText::new("Add a head or tool from another configuration").strong());
                ui.horizontal(|ui| {
                    let text = self
                        .add_pick
                        .and_then(|i| self.sources.get(i))
                        .map_or_else(
                            || "Choose…".to_owned(),
                            |(f, k, n)| format!("{n} — {k} in {}", short(f)),
                        );
                    egui::ComboBox::from_id_salt("lynx-add")
                        .selected_text(text)
                        .width(420.0)
                        .show_ui(ui, |ui| {
                            for (i, (f, k, n)) in self.sources.iter().enumerate() {
                                if ui
                                    .selectable_label(
                                        self.add_pick == Some(i),
                                        format!("{n} — {k} in {}", short(f)),
                                    )
                                    .clicked()
                                {
                                    self.add_pick = Some(i);
                                    self.add_as = n.clone();
                                }
                            }
                        });
                    ui.label("as");
                    ui.add(egui::TextEdit::singleline(&mut self.add_as).desired_width(110.0));
                    let pick = self.add_pick.and_then(|i| self.sources.get(i)).cloned();
                    if ui
                        .add_enabled(pick.is_some() && !self.add_as.trim().is_empty(), egui::Button::new("Add"))
                        .clicked()
                    {
                        if let Some((f, _, n)) = pick {
                            let to = self.add_as.trim();
                            action = Some(Action::Add {
                                device: self.device.clone(),
                                from: f,
                                spec: if to == n { n } else { format!("{n}={to}") },
                            });
                        }
                    }
                });
                if self.sources.is_empty() {
                    ui.label(RichText::new("No other configurations found near this workspace.").weak());
                }
            });
        });
        action
    }
}

fn short(p: &std::path::Path) -> String {
    let parts: Vec<String> = p
        .iter()
        .rev()
        .take(3)
        .map(|c| c.to_string_lossy().into_owned())
        .collect();
    parts.into_iter().rev().collect::<Vec<_>>().join("/")
}
