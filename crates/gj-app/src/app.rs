//! The window: workspace bar, method list, step list, step editor, output.

use crate::agent::{self, Agent, FromAgent, McpSetup};
use crate::model::{self, Draft, Loaded, StepEdit};
use eframe::egui::{self, Color32, RichText};
use mm4_format::compat::{self, Finding, Fix, Level};
use serde_json::Value as Json;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Instant, SystemTime};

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
    /// The choice made in each finding's list, by finding.
    choices: HashMap<String, String>,
    add_device: String,
    add_command: String,
    /// Save a screenshot of the window to this file after a few frames, then close.
    screenshot: Option<PathBuf>,
    frames: u32,
    chat: Chat,
    ctx: Option<egui::Context>,
}

/// One line of the agent conversation.
enum Entry {
    You(String),
    Agent(String),
    Thought(String),
    Tool {
        id: String,
        title: String,
        status: String,
    },
    Note(String, bool),
}

/// A permission request: (request id, what, options as (id, name, kind)).
type Ask = (Json, String, Vec<(String, String, String)>);

/// The agent panel's state.
struct Chat {
    open: bool,
    agent: Option<Agent>,
    choice: usize,
    custom: String,
    entries: Vec<Entry>,
    prompt: String,
    busy: bool,
    pending: Vec<Ask>,
    /// Where the agent's green-jeans server writes its drafts.
    draft_dir: PathBuf,
    seen: BTreeMap<String, SystemTime>,
    last_poll: Instant,
    introduced: bool,
}

impl Chat {
    fn new() -> Chat {
        let draft_dir =
            std::env::temp_dir().join(format!("green-jeans-drafts-{}", std::process::id()));
        Chat {
            open: false,
            agent: None,
            choice: 0,
            custom: String::new(),
            entries: Vec::new(),
            prompt: String::new(),
            busy: false,
            pending: Vec::new(),
            draft_dir,
            seen: BTreeMap::new(),
            last_poll: Instant::now(),
            introduced: false,
        }
    }

    fn note(&mut self, text: impl Into<String>, error: bool) {
        self.entries.push(Entry::Note(text.into(), error));
    }

    /// The command for the chosen agent: (program, args).
    fn command(&self) -> Result<(PathBuf, Vec<String>), String> {
        if self.choice < agent::KNOWN.len() {
            let (label, prog, args) = agent::KNOWN[self.choice];
            let path = agent::find_program(prog)
                .ok_or_else(|| format!("{label} isn't installed here ({prog} not found)"))?;
            Ok((path, args.iter().map(|a| (*a).to_owned()).collect()))
        } else {
            let mut words = self.custom.split_whitespace();
            let prog = words.next().ok_or("type the agent's command")?;
            let path = agent::find_program(prog).ok_or_else(|| format!("{prog} not found"))?;
            Ok((path, words.map(str::to_owned).collect()))
        }
    }
}

/// The gj program for the agent's MCP server: next to this app, else on PATH.
fn gj_program() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join("gj")))
        .filter(|p| p.is_file())
        .or_else(|| agent::find_program("gj"))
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
            choices: HashMap::new(),
            add_device: String::new(),
            add_command: String::new(),
            screenshot: start.screenshot.clone(),
            frames: 0,
            chat: Chat::new(),
            ctx: None,
        };
        app.chat.open = start.show_agent;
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

    fn open_agent_draft(&mut self, name: &str) {
        let Some(l) = &self.loaded else { return };
        let path = self.chat.draft_dir.join(name);
        let parsed = mm4_format::Method::read(&path).map_err(|e| e.to_string());
        match parsed {
            Ok(m) => {
                let findings = l.check(&m);
                let rel = PathBuf::from("agent").join(name);
                let keep = self
                    .draft
                    .as_ref()
                    .filter(|d| d.rel == rel)
                    .and(self.selected);
                self.draft = Some(Draft {
                    method: m,
                    rel,
                    dirty: true,
                    findings,
                });
                match keep {
                    Some(i) => self.select_step(i),
                    None => {
                        self.selected = None;
                        self.edit = None;
                    }
                }
            }
            Err(e) => self.status = format!("Couldn't read the agent's draft {name}: {e}"),
        }
    }

    /// Pick up drafts the agent wrote; reload the one on screen if it changed.
    fn poll_drafts(&mut self) {
        if self.chat.last_poll.elapsed().as_millis() < 400 {
            return;
        }
        self.chat.last_poll = Instant::now();
        let Ok(entries) = std::fs::read_dir(&self.chat.draft_dir) else {
            return;
        };
        let mut changed = Vec::new();
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !name.ends_with(".met") {
                continue;
            }
            let Ok(modified) = e.metadata().and_then(|m| m.modified()) else {
                continue;
            };
            if self.chat.seen.get(&name) != Some(&modified) {
                self.chat.seen.insert(name.clone(), modified);
                changed.push(name);
            }
        }
        for name in changed {
            let showing = self
                .draft
                .as_ref()
                .is_some_and(|d| d.rel == PathBuf::from("agent").join(&name));
            if showing || self.draft.is_none() {
                self.open_agent_draft(&name);
            }
        }
    }

    fn start_agent(&mut self) {
        let Some(l) = &self.loaded else {
            self.chat
                .note("Open a workspace first: the agent works on it.", true);
            return;
        };
        let Some(gj) = gj_program() else {
            self.chat.note(
                "gj isn't installed (needed for the agent's green-jeans tools).",
                true,
            );
            return;
        };
        let (program, args) = match self.chat.command() {
            Ok(c) => c,
            Err(e) => {
                self.chat.note(e, true);
                return;
            }
        };
        let pd = self.program_data_text.trim();
        let setup = McpSetup {
            gj,
            workspace: l.ws.folder.clone(),
            program_data: (!pd.is_empty()).then(|| PathBuf::from(pd)),
            learn_from: l.ws.folder.parent().map(std::path::Path::to_path_buf),
            draft_dir: self.chat.draft_dir.clone(),
        };
        let _ = std::fs::create_dir_all(&self.chat.draft_dir);
        let ctx = self.ctx.clone();
        match Agent::start(&program, &args, &l.ws.folder, &setup, move || {
            if let Some(c) = &ctx {
                c.request_repaint();
            }
        }) {
            Ok(a) => {
                self.chat
                    .note(format!("Starting {}…", program.display()), false);
                self.chat.agent = Some(a);
                self.chat.introduced = false;
            }
            Err(e) => self.chat.note(e, true),
        }
    }

    fn agent_events(&mut self) {
        let mut events = Vec::new();
        if let Some(a) = &self.chat.agent {
            while let Ok(e) = a.events.try_recv() {
                events.push(e);
            }
        }
        for e in events {
            match e {
                FromAgent::Ready { agent } => self.chat.note(
                    format!("{agent} is ready, with the green-jeans tools on this workspace."),
                    false,
                ),
                FromAgent::Text(t) => match self.chat.entries.last_mut() {
                    Some(Entry::Agent(s)) => s.push_str(&t),
                    _ => self.chat.entries.push(Entry::Agent(t)),
                },
                FromAgent::Thought(t) => match self.chat.entries.last_mut() {
                    Some(Entry::Thought(s)) => s.push_str(&t),
                    _ => self.chat.entries.push(Entry::Thought(t)),
                },
                FromAgent::Tool { id, title, status } => {
                    let existing = self.chat.entries.iter_mut().rev().find_map(|e| match e {
                        Entry::Tool {
                            id: i,
                            title: t,
                            status: s,
                        } if *i == id => Some((t, s)),
                        _ => None,
                    });
                    match existing {
                        Some((t, s)) => {
                            if !title.is_empty() {
                                *t = title;
                            }
                            if !status.is_empty() {
                                *s = status;
                            }
                        }
                        None => self.chat.entries.push(Entry::Tool { id, title, status }),
                    }
                }
                FromAgent::Permission {
                    request,
                    title,
                    options,
                } => self.chat.pending.push((request, title, options)),
                FromAgent::TurnEnded(reason) => {
                    self.chat.busy = false;
                    if reason != "end_turn" {
                        self.chat.note(format!("(stopped: {reason})"), false);
                    }
                }
                FromAgent::Error(e) => {
                    self.chat.busy = false;
                    self.chat.note(e, true);
                }
                FromAgent::Exited(tail) => {
                    self.chat.busy = false;
                    self.chat.agent = None;
                    self.chat.pending.clear();
                    let more = if tail.is_empty() {
                        String::new()
                    } else {
                        format!(":\n{tail}")
                    };
                    self.chat.note(format!("The agent stopped{more}"), true);
                }
            }
        }
    }

    fn send_prompt(&mut self) {
        let text = self.chat.prompt.trim().to_owned();
        if text.is_empty() {
            return;
        }
        let Some(a) = &self.chat.agent else { return };
        // The first message says what the agent is working with.
        let full = if self.chat.introduced {
            text.clone()
        } else {
            let ws = self
                .loaded
                .as_ref()
                .map(|l| format!("{} ({})", l.ws.name, l.ws.folder.display()))
                .unwrap_or_default();
            format!(
                "You are helping build Method Manager 4 (MM4) methods with the green-jeans MCP tools. \
                 The workspace {ws} is already open in them. Use list_commands and describe_command, build \
                 with new_method/open_method and add_step/set_params, and run check_method and \
                 simulate_method. Your drafts appear live in the user's Green Jeans window. Don't call \
                 save_method unless the user asks.\n\n{text}"
            )
        };
        match a.prompt(&full) {
            Ok(()) => {
                self.chat.introduced = true;
                self.chat.entries.push(Entry::You(text));
                self.chat.prompt.clear();
                self.chat.busy = true;
            }
            Err(e) => self.chat.note(e, true),
        }
    }

    fn agent_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Agent");
        ui.horizontal(|ui| {
            let running = self.chat.agent.is_some();
            ui.add_enabled_ui(!running, |ui| {
                let names: Vec<&str> = agent::KNOWN
                    .iter()
                    .map(|k| k.0)
                    .chain(["Custom…"])
                    .collect();
                egui::ComboBox::from_id_salt("agent-choice")
                    .selected_text(names.get(self.chat.choice).copied().unwrap_or("Custom…"))
                    .show_ui(ui, |ui| {
                        for (i, n) in names.iter().enumerate() {
                            let installed = agent::KNOWN
                                .get(i)
                                .is_none_or(|k| agent::find_program(k.1).is_some());
                            let text = if installed {
                                (*n).to_owned()
                            } else {
                                format!("{n} (not installed)")
                            };
                            ui.selectable_value(&mut self.chat.choice, i, text);
                        }
                    });
            });
            if running {
                if ui.button("Stop").clicked() {
                    self.chat.agent = None;
                    self.chat.busy = false;
                    self.chat.pending.clear();
                    self.chat.note("Agent stopped.", false);
                }
            } else if ui.button("Start").clicked() {
                self.start_agent();
            }
        });
        if self.chat.choice >= agent::KNOWN.len() && self.chat.agent.is_none() {
            ui.add(
                egui::TextEdit::singleline(&mut self.chat.custom)
                    .hint_text("ACP agent command, e.g. my-agent --acp"),
            );
        }
        ui.separator();
        let mut answer: Option<(usize, Option<String>)> = None;
        let height = ui.available_height() - 110.0;
        egui::ScrollArea::vertical()
            .id_salt("chat")
            .max_height(height.max(80.0))
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for e in &self.chat.entries {
                    match e {
                        Entry::You(t) => {
                            ui.label(RichText::new(format!("You: {t}")).strong());
                        }
                        Entry::Agent(t) => {
                            ui.label(t.as_str());
                        }
                        Entry::Thought(t) => {
                            ui.label(RichText::new(t.as_str()).italics().weak().small());
                        }
                        Entry::Tool { title, status, .. } => {
                            let mark = match status.as_str() {
                                "completed" => RichText::new("✓").color(GREEN),
                                "failed" => RichText::new("✗").color(RED),
                                _ => RichText::new("…").color(AMBER),
                            };
                            ui.horizontal(|ui| {
                                ui.label(mark);
                                ui.label(RichText::new(title.as_str()).monospace().small());
                            });
                        }
                        Entry::Note(t, err) => {
                            let rt = RichText::new(t.as_str()).small();
                            ui.label(if *err { rt.color(RED) } else { rt.weak() });
                        }
                    }
                }
                for (i, (_, title, options)) in self.chat.pending.iter().enumerate() {
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.label(RichText::new(format!("Allow: {title}?")).color(AMBER));
                        ui.horizontal_wrapped(|ui| {
                            for (id, name, _) in options {
                                if ui.button(name.as_str()).clicked() {
                                    answer = Some((i, Some(id.clone())));
                                }
                            }
                            if options.is_empty() && ui.button("Dismiss").clicked() {
                                answer = Some((i, None));
                            }
                        });
                    });
                }
            });
        if let Some((i, option)) = answer {
            if i < self.chat.pending.len() {
                let (request, _, _) = self.chat.pending.remove(i);
                if let Some(a) = &self.chat.agent {
                    if let Err(e) = a.answer(&request, option.as_deref()) {
                        self.chat.note(e, true);
                    }
                }
            }
        }
        ui.separator();
        let ready = self.chat.agent.is_some();
        let edit = ui.add_enabled(
            ready,
            egui::TextEdit::multiline(&mut self.chat.prompt)
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .hint_text("e.g. Make a method that asks how many plates, then loops over them…"),
        );
        let enter = edit.has_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.command);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(ready && !self.chat.busy, egui::Button::new("Send (⌘↵)"))
                .clicked()
                || (enter && !self.chat.busy)
            {
                self.send_prompt();
            }
            if self.chat.busy {
                ui.spinner();
                if ui.button("Cancel").clicked() {
                    if let Some(a) = &self.chat.agent {
                        let _ = a.cancel();
                    }
                }
            }
        });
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
            ui.separator();
            let label = if self.chat.agent.is_some() {
                "Agent ●"
            } else {
                "Agent"
            };
            if ui
                .selectable_label(self.chat.open, label)
                .on_hover_text("Build methods with an AI agent")
                .clicked()
            {
                self.chat.open = !self.chat.open;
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
        let mut open_draft = None;
        if !self.chat.seen.is_empty() {
            ui.label(RichText::new("Agent drafts").strong());
            let current = self.draft.as_ref().map(|d| d.rel.clone());
            for name in self.chat.seen.keys() {
                let rel = PathBuf::from("agent").join(name);
                if ui
                    .selectable_label(current.as_ref() == Some(&rel), format!("✎ {name}"))
                    .clicked()
                {
                    open_draft = Some(name.clone());
                }
            }
            ui.separator();
        }
        if let Some(name) = open_draft {
            self.open_agent_draft(&name);
            return;
        }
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
        let mut chosen_fix = None;
        for f in d.findings_at(None) {
            let c = if f.level == Level::Error { RED } else { AMBER };
            ui.label(
                RichText::new(format!("layout · {}: {}", f.what, f.message))
                    .color(c)
                    .small(),
            );
            if let Some(a) = fix_controls(ui, f, &mut self.choices) {
                chosen_fix = Some(a);
            }
        }
        let mut add = None;
        if let Some(l) = &self.loaded {
            add = add_step_row(
                ui,
                l,
                &mut self.add_device,
                &mut self.add_command,
                self.selected,
                d.method.steps.len(),
            );
        }
        ui.separator();
        let indents = model::indents(&d.method);
        let mut clicked = None;
        egui::ScrollArea::both().id_salt("steps").show(ui, |ui| {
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
        if let Some((fix, choice)) = chosen_fix {
            self.apply_fix(&fix, choice);
        }
        if let Some((device, command, at)) = add {
            self.add_step(&device, &command, at);
        }
    }

    /// Apply a finding's fix to the method on screen.
    fn apply_fix(&mut self, fix: &Fix, choice: Option<String>) {
        let (Some(l), Some(d)) = (&self.loaded, &mut self.draft) else {
            return;
        };
        match compat::apply_fix(&d.method, &l.inst, fix, choice.as_deref()) {
            Ok((_, changes)) if changes.is_empty() => self.status = "Nothing to change.".into(),
            Ok((fixed, changes)) => {
                d.method = fixed;
                d.dirty = true;
                self.status = format!("{} change(s): {}", changes.len(), changes.join("; "));
                self.recheck();
                if let Some(i) = self.selected {
                    self.select_step(i);
                }
            }
            Err(e) => self.status = e,
        }
    }

    /// Insert a step built from the command's template.
    fn add_step(&mut self, device: &str, command: &str, at: usize) {
        let (Some(l), Some(d)) = (&self.loaded, &mut self.draft) else {
            return;
        };
        let Some(dev) = l.ws.devices.iter().find(|x| x.name == device) else {
            return;
        };
        let Some(t) = l.templates.get(&dev.class_name, command) else {
            self.status = format!("No template for {command}.");
            return;
        };
        match t.build(&dev.id, &[]) {
            Ok(step) => {
                let at = at.min(d.method.steps.len());
                d.method.steps.insert(at, step);
                d.dirty = true;
                self.status =
                    format!("Added {command} at step {at}; set its parameters on the right.");
                self.recheck();
                self.select_step(at);
            }
            Err(e) => self.status = format!("Couldn't add {command}: {e}"),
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
        let mut chosen_fix = None;
        for f in d.findings_at(Some(i)) {
            let c = if f.level == Level::Error { RED } else { AMBER };
            ui.label(RichText::new(format!("{}: {}", f.what, f.message)).color(c));
            match fix_controls(ui, f, &mut self.choices) {
                Some(a) => chosen_fix = Some(a),
                None if f.fix.is_none() && !f.available.is_empty() => {
                    ui.label(
                        RichText::new(format!("available: {}", f.available.join(", "))).small(),
                    );
                }
                None => {}
            }
            if f.fix.is_none() && f.what == "tool" {
                ui.label(
                    RichText::new("Fix in the instrument configuration: gj lynx add-tool")
                        .small()
                        .weak(),
                );
            }
        }
        if let Some((fix, choice)) = chosen_fix {
            self.apply_fix(&fix, choice);
            return;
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

/// The fix control for a finding: a button, or a list of choices and a
/// button. Returns the fix (and choice) when it's clicked.
fn fix_controls(
    ui: &mut egui::Ui,
    f: &Finding,
    choices: &mut HashMap<String, String>,
) -> Option<(Fix, Option<String>)> {
    let fix = f.fix.as_ref()?;
    let key = format!("{}|{}|{:?}", f.what, f.name, f.step);
    let mut out = None;
    ui.horizontal_wrapped(|ui| match fix {
        Fix::UseDevice { to_name, .. } => {
            if ui.button(format!("Use {to_name}")).clicked() {
                out = Some((fix.clone(), None));
            }
        }
        Fix::Relink { name } => {
            if ui
                .button(format!("Relink to this workspace's {name}"))
                .clicked()
            {
                out = Some((fix.clone(), None));
            }
        }
        Fix::EnableStep { step } => {
            if ui.button(format!("Enable step {step}")).clicked() {
                out = Some((fix.clone(), None));
            }
        }
        Fix::SwapLabware { .. } | Fix::Rename { .. } => {
            let choice = choices.entry(key.clone()).or_default();
            egui::ComboBox::from_id_salt(&key)
                .selected_text(if choice.is_empty() {
                    "Replace with…"
                } else {
                    choice.as_str()
                })
                .width(220.0)
                .show_ui(ui, |ui| {
                    for a in &f.available {
                        ui.selectable_value(choice, a.clone(), a.as_str());
                    }
                });
            let label = if matches!(fix, Fix::Rename { .. }) {
                "Replace everywhere"
            } else {
                "Use it"
            };
            if ui
                .add_enabled(!choice.is_empty(), egui::Button::new(label))
                .clicked()
            {
                out = Some((fix.clone(), Some(choice.clone())));
            }
        }
    });
    out
}

/// "Add step" row: device, command, Add. Returns (device, command, position).
fn add_step_row(
    ui: &mut egui::Ui,
    l: &Loaded,
    device: &mut String,
    command: &mut String,
    selected: Option<usize>,
    len: usize,
) -> Option<(String, String, usize)> {
    if device.is_empty() || !l.ws.devices.iter().any(|d| &d.name == device) {
        if let Some(d) = l.ws.devices.first() {
            device.clone_from(&d.name);
            command.clear();
        }
    }
    let class =
        l.ws.devices
            .iter()
            .find(|d| &d.name == device)
            .map(|d| d.class_name.clone())
            .unwrap_or_default();
    let mut cmds: Vec<_> = l.templates.for_class(&class).collect();
    cmds.sort_by_key(|t| std::cmp::Reverse(t.uses));
    let at = selected.map_or(len, |i| i + 1);
    let mut out = None;
    ui.horizontal(|ui| {
        ui.label("Add step");
        egui::ComboBox::from_id_salt("add-device")
            .selected_text(device.as_str())
            .show_ui(ui, |ui| {
                for d in &l.ws.devices {
                    if ui
                        .selectable_label(*device == d.name, d.name.as_str())
                        .clicked()
                    {
                        device.clone_from(&d.name);
                        command.clear();
                    }
                }
            });
        egui::ComboBox::from_id_salt("add-command")
            .selected_text(if command.is_empty() {
                "command…"
            } else {
                command.as_str()
            })
            .width(240.0)
            .height(400.0)
            .show_ui(ui, |ui| {
                for t in &cmds {
                    ui.selectable_value(
                        command,
                        t.command_name.clone(),
                        format!("{}  ({}×)", t.command_name, t.uses),
                    );
                }
            });
        if ui
            .add_enabled(
                !command.is_empty(),
                egui::Button::new(format!("Add at {at}")),
            )
            .on_hover_text("Inserted after the selected step, with the usual parameter values")
            .clicked()
        {
            out = Some((device.clone(), command.clone(), at));
        }
    });
    out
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
        if self.ctx.is_none() {
            self.ctx = Some(ui.ctx().clone());
        }
        self.agent_events();
        self.poll_drafts();
        if self.chat.agent.is_some() {
            // Keep looking for draft changes while an agent works.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(500));
        }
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
        if self.chat.open {
            egui::Panel::right("agent")
                .resizable(true)
                .default_size(340.0)
                .show(ui, |ui| {
                    self.agent_panel(ui);
                });
        }
        egui::Panel::right("step")
            .resizable(true)
            .default_size(360.0)
            .show(ui, |ui| {
                self.step_editor(ui);
            });
        egui::CentralPanel::default().show(ui, |ui| {
            self.step_list(ui);
        });
    }
}
