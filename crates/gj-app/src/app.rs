//! The window: workspace bar, method list, step list, step editor, output.

use crate::agent::{self, Agent, FromAgent, McpSetup};
use crate::model::{self, Draft, Loaded, StepEdit};
use eframe::egui::{self, Color32, RichText};
use mm4_format::compat::{self, Finding, Fix, Level};
use mm4_format::edit;
use serde_json::Value as Json;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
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
    tool_fix: Option<ToolFix>,
    deploy: Option<DeployForm>,
    /// Steps copied or cut, for Paste.
    clip: Vec<mm4_format::Step>,
    /// Which view the middle of the window shows.
    view: View,
    /// Methods, or the Lynx builder.
    mode: Mode,
    /// The method as recipe text (Text view), and what it was made from.
    recipe_text: String,
    recipe_for: Option<PathBuf>,
    recipe_note: String,
    worktable: crate::worktable::View,
    /// The layout label picked on the worktable; its steps are marked.
    wt_label: Option<String>,
    lynx: crate::lynx::Builder,
    mm4: crate::mm4panel::Panel,
    /// ProgramData was found from the workspace (not chosen by hand).
    program_data_auto: bool,
    /// Workspaces opened before, newest first.
    recent: Vec<PathBuf>,
    /// A folder holding several workspaces: choose one.
    choose_workspace: Vec<PathBuf>,
}

/// Where the recent-workspaces list is kept.
fn recent_file() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library/Application Support/green-jeans/recent.txt"))
}

fn load_recent() -> Vec<PathBuf> {
    recent_file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|t| {
            t.lines()
                .map(PathBuf::from)
                .filter(|p| p.join("Workspace.config").is_file())
                .take(12)
                .collect()
        })
        .unwrap_or_default()
}

fn save_recent(list: &[PathBuf]) {
    if let Some(f) = recent_file() {
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let text: Vec<String> = list.iter().map(|p| p.display().to_string()).collect();
        let _ = std::fs::write(f, text.join("\n"));
    }
}

/// Folders holding a Workspace.config at or below `dir` (a few levels).
fn workspaces_in(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if dir.join("Workspace.config").is_file() {
        out.push(dir.to_path_buf());
        return;
    }
    if depth >= 3 || out.len() > 200 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .filter(|p| {
            !p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        })
        .collect();
    dirs.sort();
    for d in dirs {
        workspaces_in(&d, depth + 1, out);
    }
}

/// The "missing heads" window: every head the method needs that the
/// workspace lacks or has disabled, each with a config to bring it from.
/// The fix is a new workspace copy; the workspace itself isn't changed.
struct ToolFix {
    rows: Vec<ToolRow>,
    /// Tools found near the workspace: (device, config file, kind, name).
    sources: Vec<(String, PathBuf, String, String)>,
    out_name: String,
}

struct ToolRow {
    device: String,
    tool: String,
    /// It's in the config but disabled: only enable it.
    enable: bool,
    /// The source to bring it from (index into `sources`).
    pick: Option<usize>,
    /// Or: move the method's steps to this head the workspace has.
    instead: Option<String>,
    /// The workspace's enabled heads on that device, for `instead`.
    heads: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Steps,
    Text,
    Worktable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Methods,
    Lynx,
}

/// Things done to the selected step (and Undo/Redo).
#[derive(Clone, Copy)]
enum StepOp {
    Up,
    Down,
    Duplicate,
    Copy,
    Cut,
    Paste,
    Delete,
    Toggle,
    Undo,
    Redo,
    /// Select the step this many places away.
    Select(isize),
}

/// The "Deploy to MM4" window.
struct DeployForm {
    copy: PathBuf,
    to: String,
    mm4_closed: bool,
}

/// MM4's Workspaces folder on the Windows VM, when it's mounted.
const VM_WORKSPACES: &str = "/Volumes/[C] Windows 11.hidden/MethodManager4/Workspaces";

/// "96SV — PipetteTool in LO111 MagTool/Configuration/Lynx.config".
fn source_label(s: &(String, PathBuf, String, String), tool: &str) -> String {
    let (_, file, kind, name) = s;
    let short: Vec<_> = file
        .iter()
        .rev()
        .take(3)
        .map(|c| c.to_string_lossy().into_owned())
        .collect();
    let short: Vec<_> = short.into_iter().rev().collect();
    let r#as = if name == tool {
        String::new()
    } else {
        format!(" as {tool}")
    };
    format!("{name}{as} — {kind} in {}", short.join("/"), as = r#as)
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
            tool_fix: None,
            deploy: None,
            clip: Vec::new(),
            view: View::Steps,
            mode: Mode::Methods,
            recipe_text: String::new(),
            recipe_for: None,
            recipe_note: String::new(),
            worktable: crate::worktable::View::default(),
            wt_label: None,
            lynx: crate::lynx::Builder::default(),
            mm4: crate::mm4panel::Panel::default(),
            program_data_auto: start.program_data.is_none(),
            recent: load_recent(),
            choose_workspace: Vec::new(),
        };
        app.chat.open = start.show_agent;
        app.view = match start.view.as_deref() {
            Some("text") => View::Text,
            Some("worktable") => View::Worktable,
            _ => View::Steps,
        };
        if let Some(t) = &start.mm4 {
            app.mm4.connect_to(t, None);
        }
        if let Some(c) = &start.lynx {
            app.mode = Mode::Lynx;
            app.lynx.selected = (!c.is_empty()).then(|| c.clone());
        }
        if start.workspace.is_some() {
            app.open_workspace();
            if let Some(m) = start.method {
                app.open_method(PathBuf::from(m));
                if let Some(i) = start.step {
                    app.select_step(i);
                }
                if start.fix_heads {
                    app.open_tool_fix();
                }
            }
        }
        app
    }

    /// Open a folder: a workspace opens at once; a folder of workspaces
    /// asks which one.
    fn open_folder(&mut self, folder: PathBuf) {
        let mut found = Vec::new();
        workspaces_in(&folder, 0, &mut found);
        match found.len() {
            0 => self.status = format!("No MM4 workspace in {}.", folder.display()),
            1 => {
                self.workspace_text = found[0].display().to_string();
                self.open_workspace();
            }
            _ => self.choose_workspace = found,
        }
    }

    fn open_workspace(&mut self) {
        let folder = PathBuf::from(self.workspace_text.trim());
        if self.program_data_auto {
            self.program_data_text = mm4_format::instrument::find_program_data(&folder)
                .first()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
        }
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
                let canon = folder.canonicalize().unwrap_or(folder.clone());
                self.recent
                    .retain(|p| p.canonicalize().ok().as_ref() != Some(&canon));
                self.recent.insert(0, canon);
                self.recent.truncate(12);
                save_recent(&self.recent);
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
                self.draft = Some(Draft::new(m, rel, false, findings));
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
                self.draft = Some(Draft::new(m, rel, true, findings));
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
        if let (Some(e), Some(l), Some(d)) = (&mut self.edit, &self.loaded, &self.draft) {
            if let Some(s) = d.method.steps.get(i) {
                e.choices = e
                    .fields
                    .iter()
                    .map(|(k, _, _)| compat::choices_for(&d.method, s, k, &l.ws, &l.inst))
                    .collect();
            }
        }
    }

    /// Move, copy, delete, … the selected step; Undo and Redo.
    fn step_op(&mut self, op: StepOp) {
        let Some(d) = &mut self.draft else { return };
        let n = d.method.steps.len();
        let sel = self.selected.filter(|&i| i < n);
        let mut new_sel = sel;
        let msg = match (op, sel) {
            (StepOp::Undo, _) => {
                if !d.undo() {
                    return;
                }
                new_sel = sel.filter(|&i| i < d.method.steps.len());
                "Undone.".to_owned()
            }
            (StepOp::Redo, _) => {
                if !d.redo() {
                    return;
                }
                new_sel = sel.filter(|&i| i < d.method.steps.len());
                "Redone.".to_owned()
            }
            (StepOp::Paste, _) if !self.clip.is_empty() => {
                let at = sel.map_or(n, |i| i + 1);
                for (k, s) in self.clip.iter().enumerate() {
                    d.method.steps.insert(at + k, s.clone());
                }
                d.changed();
                new_sel = Some(at);
                format!("Pasted {} at step {at}.", self.clip[0].command_name)
            }
            (_, None) => return,
            (StepOp::Up, Some(i)) if i > 0 => {
                d.method.steps.swap(i, i - 1);
                d.changed();
                new_sel = Some(i - 1);
                format!("Moved step {i} up.")
            }
            (StepOp::Down, Some(i)) if i + 1 < n => {
                d.method.steps.swap(i, i + 1);
                d.changed();
                new_sel = Some(i + 1);
                format!("Moved step {i} down.")
            }
            (StepOp::Duplicate, Some(i)) => {
                let s = d.method.steps[i].clone();
                d.method.steps.insert(i + 1, s);
                d.changed();
                new_sel = Some(i + 1);
                format!("Duplicated step {i}.")
            }
            (StepOp::Copy, Some(i)) => {
                self.clip = vec![d.method.steps[i].clone()];
                format!("Copied step {i} {}.", d.method.steps[i].command_name)
            }
            (StepOp::Cut, Some(i)) => {
                let s = d.method.steps.remove(i);
                d.changed();
                let msg = format!("Cut step {i} {}.", s.command_name);
                self.clip = vec![s];
                new_sel = (n > 1).then(|| i.min(n - 2));
                msg
            }
            (StepOp::Delete, Some(i)) => {
                let s = d.method.steps.remove(i);
                d.changed();
                new_sel = (n > 1).then(|| i.min(n - 2));
                format!("Deleted step {i} {}; Undo brings it back.", s.command_name)
            }
            (StepOp::Toggle, Some(i)) => {
                let s = &mut d.method.steps[i];
                s.enabled = !s.enabled;
                let msg = format!(
                    "Step {i} {}.",
                    if s.enabled { "enabled" } else { "disabled" }
                );
                d.changed();
                msg
            }
            (StepOp::Select(delta), Some(i)) => {
                let j = (i as isize + delta).clamp(0, n as isize - 1) as usize;
                if j != i {
                    self.select_step(j);
                }
                return;
            }
            _ => return,
        };
        self.status = msg;
        self.recheck();
        match new_sel {
            Some(i) => self.select_step(i),
            None => {
                self.selected = None;
                self.edit = None;
            }
        }
    }

    /// Keyboard shortcuts for the step list, when no text field has focus.
    fn step_keys(&mut self, ctx: &egui::Context) {
        if self.draft.is_none() || ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        use egui::{Key, KeyboardShortcut as K, Modifiers as M};
        let ops = ctx.input_mut(|i| {
            let mut ops = Vec::new();
            if i.consume_shortcut(&K::new(M::COMMAND | M::SHIFT, Key::Z)) {
                ops.push(StepOp::Redo);
            }
            if i.consume_shortcut(&K::new(M::COMMAND, Key::Z)) {
                ops.push(StepOp::Undo);
            }
            if i.consume_shortcut(&K::new(M::COMMAND, Key::D)) {
                ops.push(StepOp::Duplicate);
            }
            if i.consume_shortcut(&K::new(M::ALT, Key::ArrowUp)) {
                ops.push(StepOp::Up);
            }
            if i.consume_shortcut(&K::new(M::ALT, Key::ArrowDown)) {
                ops.push(StepOp::Down);
            }
            if i.consume_shortcut(&K::new(M::NONE, Key::ArrowUp)) {
                ops.push(StepOp::Select(-1));
            }
            if i.consume_shortcut(&K::new(M::NONE, Key::ArrowDown)) {
                ops.push(StepOp::Select(1));
            }
            if i.consume_shortcut(&K::new(M::NONE, Key::Delete))
                || i.consume_shortcut(&K::new(M::NONE, Key::Backspace))
            {
                ops.push(StepOp::Delete);
            }
            for e in &i.events {
                match e {
                    egui::Event::Copy => ops.push(StepOp::Copy),
                    egui::Event::Cut => ops.push(StepOp::Cut),
                    egui::Event::Paste(_) => ops.push(StepOp::Paste),
                    _ => {}
                }
            }
            ops
        });
        for op in ops {
            self.step_op(op);
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui
                .button("Open workspace…")
                .on_hover_text("A workspace folder, or a folder of them (e.g. MM4's Workspaces)")
                .clicked()
            {
                let mut dialog = rfd::FileDialog::new().set_title("MM4 workspace folder");
                if Path::new(VM_WORKSPACES).is_dir() {
                    dialog = dialog.set_directory(VM_WORKSPACES);
                }
                if let Some(p) = dialog.pick_folder() {
                    self.open_folder(p);
                }
            }
            let mut pick = None;
            ui.add_enabled_ui(!self.recent.is_empty(), |ui| {
                ui.menu_button("Recent ▾", |ui| {
                    for p in &self.recent {
                        let name = p
                            .file_name()
                            .map(|n| n.to_string_lossy())
                            .unwrap_or_default();
                        if ui
                            .button(name.as_ref())
                            .on_hover_text(p.display().to_string())
                            .clicked()
                        {
                            pick = Some(p.clone());
                            ui.close();
                        }
                    }
                });
            });
            if let Some(p) = pick {
                self.workspace_text = p.display().to_string();
                self.open_workspace();
            }
            if let Some(l) = &self.loaded {
                ui.label(RichText::new(&l.ws.name).strong())
                    .on_hover_text(l.ws.folder.display().to_string());
                if ui.small_button("Reload").clicked() {
                    self.open_workspace();
                }
            }
            ui.separator();
            let pd = self.program_data_text.trim();
            let shown = if pd.is_empty() {
                "none found".to_owned()
            } else {
                Path::new(pd)
                    .iter()
                    .rev()
                    .take(2)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .map(|c| c.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/")
            };
            ui.label(RichText::new(format!(
                "ProgramData: {shown}{}",
                if self.program_data_auto {
                    " (found)"
                } else {
                    ""
                }
            )))
            .on_hover_text(if pd.is_empty() {
                "No ProgramData lists (tip boxes, tip types) found near the workspace".to_owned()
            } else {
                pd.to_owned()
            });
            ui.menu_button("⋯", |ui| {
                if ui.button("Choose ProgramData folder…").clicked() {
                    ui.close();
                    if let Some(p) = rfd::FileDialog::new()
                        .set_title("MM4 ProgramData folder")
                        .pick_folder()
                    {
                        self.program_data_text = p.display().to_string();
                        self.program_data_auto = false;
                        if self.loaded.is_some() {
                            self.open_workspace();
                        }
                    }
                }
                if ui.button("Find it from the workspace").clicked() {
                    ui.close();
                    self.program_data_auto = true;
                    if self.loaded.is_some() {
                        self.open_workspace();
                    }
                }
            });
            ui.separator();
            ui.selectable_value(&mut self.mode, Mode::Methods, "Methods");
            ui.selectable_value(&mut self.mode, Mode::Lynx, "Lynx builder")
                .on_hover_text("See and change the instrument configuration (Lynx.config)");
            ui.separator();
            let (colour, word) = self.mm4.light();
            let text = RichText::new(format!("MM4 ● {word}")).color(colour);
            if ui
                .selectable_label(self.mm4.open, text)
                .on_hover_text("What MM4 on the instrument PC is doing (read-only)")
                .clicked()
            {
                self.mm4.open = !self.mm4.open;
            }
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
        let mut new = false;
        ui.horizontal(|ui| {
            new = ui.button("+ New method").clicked();
        });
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
        if new {
            self.new_method();
            return;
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

    /// Carry out a Lynx builder change in a workspace copy, then reopen.
    fn lynx_action(&mut self, a: crate::lynx::Action) {
        use crate::lynx::Action;
        let Some(l) = &self.loaded else { return };
        let ws = l.ws.folder.clone();
        let in_place = ws.join("gj-changes.txt").is_file();
        let out = if in_place {
            None
        } else {
            Some(ws.with_file_name(unique_name(&ws, &format!("{} gj lynx", l.ws.name))))
        };
        let result = match &a {
            Action::Change {
                device,
                component,
                changes,
            } => edit::change_component(&ws, device, component, changes, out.as_deref()),
            Action::Remove { device, component } => {
                edit::remove_component(&ws, device, component, out.as_deref())
            }
            Action::Add { device, from, spec } => edit::add_tool(&edit::AddToolArgs {
                workspace: ws.clone(),
                from: from.clone(),
                tools: vec![spec.clone()],
                out: out.clone().unwrap_or_else(|| ws.clone()),
                disabled: false,
                device: device.clone(),
            }),
        };
        match result {
            Ok(lines) => {
                self.output = lines.join("\n");
                let target = out.unwrap_or(ws);
                let draft = self.draft.take();
                self.workspace_text = target.display().to_string();
                self.open_workspace();
                self.draft = draft;
                self.recheck();
                self.lynx.selected = match &a {
                    Action::Remove { .. } => None,
                    Action::Change { component, .. } => Some(component.clone()),
                    Action::Add { spec, .. } => Some(
                        spec.split_once('=')
                            .map_or(spec.as_str(), |(_, b)| b)
                            .to_owned(),
                    ),
                };
                self.lynx.edits_for = None;
                self.lynx.confirm_remove = false;
                self.status = format!(
                    "{} Deploy to MM4… puts it on the instrument.",
                    if in_place {
                        format!("Changed {}.", target.display())
                    } else {
                        format!("Made the copy {} with the change.", target.display())
                    }
                );
            }
            Err(e) => self.status = format!("Not changed: {e}"),
        }
    }

    /// Start a new, empty method (edit it in Text or with Add step).
    fn new_method(&mut self) {
        let Some(l) = &self.loaded else { return };
        let m = mm4_format::recipe::empty_method();
        let findings = l.check(&m);
        self.draft = Some(Draft::new(
            m,
            PathBuf::from("New method.met"),
            true,
            findings,
        ));
        self.selected = None;
        self.edit = None;
        self.recipe_for = None;
        self.view = View::Text;
        self.recipe_text = format!(
            "{}\n# A new method. One `Command @Device` line per step, its parameters\n\
             # under it as `key = value`. Apply text, then Save as….\n\nComment @Logic\n    Comment = New method\n",
            mm4_format::recipe::HEADER
        );
        self.recipe_note.clear();
        self.status = "New method: write it as text, or use Add step.".into();
    }

    /// The method as recipe text, editable; Apply turns it back into steps.
    fn recipe_view(&mut self, ui: &mut egui::Ui) {
        let (Some(l), Some(d)) = (&self.loaded, &mut self.draft) else {
            return;
        };
        let mut refresh = self.recipe_for.as_ref() != Some(&d.rel) || self.recipe_text.is_empty();
        let mut apply = false;
        let mut full = false;
        ui.horizontal(|ui| {
            apply = ui
                .button("Apply text")
                .on_hover_text("Rebuild the method's steps from this text (Undo goes back)")
                .clicked();
            if ui.button("Reload from method").clicked() {
                refresh = true;
            }
            if ui
                .button("Show every parameter")
                .on_hover_text("Write all parameters, not only those that differ from the usual")
                .clicked()
            {
                refresh = true;
                full = true;
            }
            if ui.button("Save recipe…").clicked() {
                let stem = d
                    .rel
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "method".into());
                if let Some(p) = rfd::FileDialog::new()
                    .set_file_name(format!("{stem}.recipe"))
                    .add_filter("Recipe", &["recipe", "txt"])
                    .save_file()
                {
                    self.recipe_note = match std::fs::write(&p, &self.recipe_text) {
                        Ok(()) => format!("Saved {}", p.display()),
                        Err(e) => format!("Not saved: {e}"),
                    };
                }
            }
            if ui.button("Open recipe…").clicked() {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("Recipe", &["recipe", "txt"])
                    .pick_file()
                {
                    match std::fs::read_to_string(&p) {
                        Ok(t) => {
                            self.recipe_text = t;
                            self.recipe_note =
                                format!("Opened {}; Apply text to use it.", p.display());
                        }
                        Err(e) => self.recipe_note = format!("Couldn't read it: {e}"),
                    }
                }
            }
        });
        if refresh {
            match mm4_format::recipe::export(&d.method, &l.ws, &l.templates, full, None) {
                Ok(t) => {
                    self.recipe_text = t;
                    self.recipe_note.clear();
                }
                Err(e) => self.recipe_note = e,
            }
            self.recipe_for = Some(d.rel.clone());
        }
        if apply {
            let built = mm4_format::recipe::parse(&self.recipe_text).and_then(|r| {
                mm4_format::recipe::assemble(&r, &l.ws, &l.templates, Some(d.method.clone()))
            });
            match built {
                Ok((m, notes)) => {
                    let n = m.steps.len();
                    d.method = m;
                    d.changed();
                    d.findings = l.check(&d.method);
                    self.recipe_note = if notes.is_empty() {
                        format!("Applied: {n} steps.")
                    } else {
                        format!("Applied: {n} steps. {}", notes.join("; "))
                    };
                    self.selected = None;
                    self.edit = None;
                }
                Err(e) => self.recipe_note = e,
            }
        }
        if !self.recipe_note.is_empty() {
            let bad = self.recipe_note.starts_with("line ") || self.recipe_note.contains(": line ");
            ui.label(RichText::new(&self.recipe_note).color(if bad { RED } else { GREEN }));
        }
        egui::ScrollArea::both().id_salt("recipe").show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut self.recipe_text)
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .desired_rows(40),
            );
        });
    }

    fn worktable_view(&mut self, ui: &mut egui::Ui) {
        let Some(l) = &self.loaded else { return };
        let places = self
            .draft
            .as_ref()
            .map(|d| compat::placements(&d.method, &l.inst))
            .unwrap_or_default();
        crate::worktable::show(ui, &mut self.worktable, &l.ws, &places, &mut self.wt_label);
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
        let mut remote_ok = d.method.user_permission;
        let toggled_remote = ui
            .checkbox(
                &mut remote_ok,
                "Can be started remotely (User Permission Level)",
            )
            .on_hover_text(
                "MM4 only starts a method from gj remote (or any remote client) when this is set. \
                 Save as… and deploy to use it.",
            )
            .changed();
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
        let mut op = None;
        ui.horizontal_wrapped(|ui| {
            let sel = self.selected.is_some();
            let mut b = |ui: &mut egui::Ui, on: bool, label: &str, tip: &str, o: StepOp| {
                if ui
                    .add_enabled(on, egui::Button::new(label))
                    .on_hover_text(tip)
                    .clicked()
                {
                    op = Some(o);
                }
            };
            b(ui, sel, "↑", "Move up (⌥↑)", StepOp::Up);
            b(ui, sel, "↓", "Move down (⌥↓)", StepOp::Down);
            b(ui, sel, "Duplicate", "⌘D", StepOp::Duplicate);
            b(ui, sel, "Copy", "⌘C", StepOp::Copy);
            b(ui, sel, "Cut", "⌘X", StepOp::Cut);
            b(
                ui,
                !self.clip.is_empty(),
                "Paste",
                "⌘V: after the selected step",
                StepOp::Paste,
            );
            b(
                ui,
                sel,
                "Enable/Disable",
                "Turn the step on or off",
                StepOp::Toggle,
            );
            b(ui, sel, "Delete", "⌫", StepOp::Delete);
            ui.separator();
            b(ui, d.can_undo(), "Undo", "⌘Z", StepOp::Undo);
            b(ui, d.can_redo(), "Redo", "⇧⌘Z", StepOp::Redo);
        });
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
                if let Some(label) = &self.wt_label {
                    let uses = s.parameters.iter().any(|p| {
                        p.value.as_ref().and_then(mm4_format::Value::as_text)
                            == Some(label.as_str())
                    });
                    if uses {
                        text.push_str(&format!("   ◆ {label}"));
                    }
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
        if let Some(o) = op {
            self.step_op(o);
        }
        if toggled_remote {
            if let Some(d) = &mut self.draft {
                d.method.user_permission = remote_ok;
                d.changed();
                self.status = if remote_ok {
                    "MM4 may now start this method remotely (once saved and deployed).".into()
                } else {
                    "MM4 won't start this method remotely.".into()
                };
            }
        }
    }

    /// Apply a finding's fix to the method on screen.
    fn apply_fix(&mut self, fix: &Fix, choice: Option<String>) {
        if fix.is_workspace_change() {
            self.open_tool_fix();
            return;
        }
        let (Some(l), Some(d)) = (&self.loaded, &mut self.draft) else {
            return;
        };
        match compat::apply_fix(&d.method, &l.inst, fix, choice.as_deref()) {
            Ok((_, changes)) if changes.is_empty() => self.status = "Nothing to change.".into(),
            Ok((fixed, changes)) => {
                d.method = fixed;
                d.changed();
                self.status = format!("{} change(s): {}", changes.len(), changes.join("; "));
                self.recheck();
                if let Some(i) = self.selected {
                    self.select_step(i);
                }
            }
            Err(e) => self.status = e,
        }
    }

    /// Open the missing-heads window for every head the method lacks.
    fn open_tool_fix(&mut self) {
        let (Some(l), Some(d)) = (&self.loaded, &self.draft) else {
            return;
        };
        let mut rows: Vec<ToolRow> = Vec::new();
        for f in &d.findings {
            let (device, tool, enable) = match &f.fix {
                Some(Fix::AddTool { device, tool }) => (device, tool, false),
                Some(Fix::EnableTool { device, tool }) => (device, tool, true),
                _ => continue,
            };
            if !rows.iter().any(|r| &r.device == device && &r.tool == tool) {
                let heads = l
                    .inst
                    .components
                    .get(device)
                    .map(|cs| {
                        cs.iter()
                            .filter(|c| c.kind == "PipetteTool" && &c.name != tool)
                            .filter(|c| {
                                !c.settings
                                    .iter()
                                    .any(|(k, v)| k == "Enabled" && v.eq_ignore_ascii_case("false"))
                            })
                            .map(|c| c.name.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                rows.push(ToolRow {
                    device: device.clone(),
                    tool: tool.clone(),
                    enable,
                    pick: None,
                    instead: None,
                    heads,
                });
            }
        }
        // Look beside the workspace and one level up, and beside the
        // ProgramData folder (where other instruments' folders often are).
        // Not wider: on the VM share that would scan the whole drive.
        let ws = &l.ws.folder;
        let pd = self.program_data_text.trim();
        let folders: Vec<PathBuf> = ws
            .ancestors()
            .skip(1)
            .take(2)
            .map(Path::to_path_buf)
            .chain(
                (!pd.is_empty())
                    .then(|| Path::new(pd).parent().map(Path::to_path_buf))
                    .flatten(),
            )
            .collect();
        let mut sources = Vec::new();
        let mut devices: Vec<&String> = rows.iter().map(|r| &r.device).collect();
        devices.dedup();
        for dev in devices {
            for (file, kind, name) in edit::find_tools(&folders, dev) {
                sources.push((dev.clone(), file, kind, name));
            }
        }
        let mut tf = ToolFix {
            rows,
            sources,
            out_name: String::new(),
        };
        pick_defaults(&mut tf, ws);
        let tools: Vec<_> = tf.rows.iter().map(|r| r.tool.as_str()).collect();
        tf.out_name = unique_name(ws, &format!("{} gj {}", l.ws.name, tools.join("+")));
        self.tool_fix = Some(tf);
    }

    fn tool_fix_window(&mut self, ctx: &egui::Context) {
        let Some(tf) = &mut self.tool_fix else { return };
        let mut open = true;
        let mut make = false;
        let mut browse = false;
        egui::Window::new("Missing heads")
            .open(&mut open)
            .collapsible(false)
            .default_width(620.0)
            .show(ctx, |ui| {
                ui.label(
                    "MM4 won't open this method until the instrument configuration has these \
                     heads, enabled. Green Jeans makes a copy of the workspace with them and \
                     reopens the method there; this workspace isn't changed.",
                );
                ui.add_space(6.0);
                egui::Grid::new("tool-rows")
                    .num_columns(2)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        for (ri, r) in tf.rows.iter_mut().enumerate() {
                            ui.label(RichText::new(format!("{} · {}", r.tool, r.device)).strong());
                            if !r.heads.is_empty() {
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.radio_value(&mut r.instead, None, if r.enable {
                                            "Enable it"
                                        } else {
                                            "Bring it in"
                                        });
                                        for h in &r.heads {
                                            ui.radio_value(
                                                &mut r.instead,
                                                Some(h.clone()),
                                                format!("Use {h} instead"),
                                            )
                                            .on_hover_text(format!(
                                                "Move the method's {} steps to {h}, as real {h} steps (no workspace copy)",
                                                r.tool
                                            ));
                                        }
                                    });
                                });
                                ui.end_row();
                                ui.label("");
                            }
                            if let Some(h) = &r.instead {
                                ui.label(format!(
                                    "The method's {} steps become {h} steps; values are kept where {h} has the parameter.",
                                    r.tool
                                ));
                            } else if r.enable {
                                ui.label("It's there but disabled: enable it.");
                            } else {
                                let text = r.pick.and_then(|i| tf.sources.get(i)).map_or_else(
                                    || "Choose where to bring it from…".to_owned(),
                                    |s| source_label(s, &r.tool),
                                );
                                let mut order: Vec<usize> = (0..tf.sources.len())
                                    .filter(|&i| tf.sources[i].0 == r.device)
                                    .collect();
                                order.sort_by_key(|&i| tf.sources[i].3 != r.tool);
                                egui::ComboBox::from_id_salt(("tool-source", ri))
                                    .selected_text(text)
                                    .width(460.0)
                                    .show_ui(ui, |ui| {
                                        if order.is_empty() {
                                            ui.label("No configs found nearby; Browse for one.");
                                        }
                                        for i in order {
                                            ui.selectable_value(
                                                &mut r.pick,
                                                Some(i),
                                                source_label(&tf.sources[i], &r.tool),
                                            );
                                        }
                                    });
                            }
                            ui.end_row();
                        }
                    });
                if ui.button("Browse for another config file…").clicked() {
                    browse = true;
                }
                ui.label(
                    RichText::new(
                        "A head with another name is added under the name the method uses. \
                         Axes it needs come with it.",
                    )
                    .small()
                    .weak(),
                );
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("New workspace copy");
                    ui.add(egui::TextEdit::singleline(&mut tf.out_name).desired_width(360.0));
                });
                let copy_needed = tf.rows.iter().any(|r| r.instead.is_none());
                let ready = tf
                    .rows
                    .iter()
                    .all(|r| r.enable || r.pick.is_some() || r.instead.is_some())
                    && (!copy_needed || !tf.out_name.trim().is_empty());
                let label = if copy_needed {
                    "Make the copy and reopen there"
                } else {
                    "Convert the method"
                };
                if ui
                    .add_enabled(ready, egui::Button::new(label))
                    .clicked()
                {
                    make = true;
                }
            });
        if browse {
            self.browse_tool_source();
        }
        if make {
            self.apply_tool_fix();
        } else if !open {
            self.tool_fix = None;
        }
    }

    /// Add a config file picked by hand to the missing-heads sources.
    fn browse_tool_source(&mut self) {
        let Some(tf) = &mut self.tool_fix else { return };
        let Some(file) = rfd::FileDialog::new()
            .set_title("A device config with the head")
            .add_filter("Config", &["config", "bak"])
            .pick_file()
        else {
            return;
        };
        let found = edit::tools_in_file(&file);
        if found.is_empty() {
            self.status = format!("{} has no heads or tools.", file.display());
            return;
        }
        let mut devices: Vec<String> = tf.rows.iter().map(|r| r.device.clone()).collect();
        devices.dedup();
        for dev in devices {
            for (kind, name) in &found {
                tf.sources
                    .push((dev.clone(), file.clone(), kind.clone(), name.clone()));
            }
        }
        // Pick from it where nothing is picked yet and it has the name.
        let n = tf.sources.len() - found.len();
        for r in tf.rows.iter_mut().filter(|r| r.pick.is_none()) {
            r.pick = (n..tf.sources.len())
                .find(|&i| tf.sources[i].0 == r.device && tf.sources[i].3 == r.tool);
        }
        self.status = format!("{}: {} heads/tools.", file.display(), found.len());
    }

    /// Carry out the Missing heads window: move steps to another head (a
    /// method change), then make the workspace copy with any heads still
    /// missing and reopen the workspace and the method (as it is on screen,
    /// edits included) from the copy.
    fn apply_tool_fix(&mut self) {
        // First, heads the method moves to (a method change, no copy).
        let moves: Vec<(String, String, String)> = self
            .tool_fix
            .as_ref()
            .map(|tf| {
                tf.rows
                    .iter()
                    .filter_map(|r| {
                        r.instead
                            .clone()
                            .map(|h| (r.device.clone(), r.tool.clone(), h))
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !moves.is_empty() {
            let (Some(l), Some(d)) = (&self.loaded, &mut self.draft) else {
                return;
            };
            let mut log = Vec::new();
            for (device, from, to) in &moves {
                let (m, notes) = mm4_format::templates::use_tool(
                    &d.method,
                    &l.ws,
                    &l.templates,
                    device,
                    from,
                    to,
                );
                d.method = m;
                log.extend(notes);
            }
            d.changed();
            self.output = log.join("\n");
            self.recheck();
            if let Some(tf) = &mut self.tool_fix {
                tf.rows.retain(|r| r.instead.is_none());
            }
            if self.tool_fix.as_ref().is_some_and(|tf| tf.rows.is_empty()) {
                self.tool_fix = None;
                self.status = "Converted the method (details below). Save as… to keep it.".into();
                return;
            }
        }
        let (Some(tf), Some(l)) = (&self.tool_fix, &self.loaded) else {
            return;
        };
        let ws = l.ws.folder.clone();
        let Some(parent) = ws.parent() else { return };
        let out = parent.join(tf.out_name.trim());
        if out.exists() {
            self.status = format!("{} already exists; choose another name.", out.display());
            return;
        }
        // Group the heads to add by source file, so each file is one step.
        let mut groups: Vec<((String, PathBuf), Vec<String>)> = Vec::new();
        for r in tf.rows.iter().filter(|r| !r.enable) {
            let Some((dev, file, _, name)) = r.pick.and_then(|i| tf.sources.get(i)) else {
                self.status = format!("Choose where to bring {} from.", r.tool);
                return;
            };
            let spec = if name == &r.tool {
                name.clone()
            } else {
                format!("{name}={}", r.tool)
            };
            let key = (dev.clone(), file.clone());
            match groups.iter_mut().find(|(k, _)| *k == key) {
                Some((_, v)) => v.push(spec),
                None => groups.push((key, vec![spec])),
            }
        }
        let enables: Vec<(String, String)> = tf
            .rows
            .iter()
            .filter(|r| r.enable)
            .map(|r| (r.device.clone(), r.tool.clone()))
            .collect();
        let mut log = Vec::new();
        let mut made = false;
        let mut result: Result<(), String> = Ok(());
        for (dev, tool) in &enables {
            let r = if made {
                edit::enable_tool(&out, dev, tool, None)
            } else {
                edit::enable_tool(&ws, dev, tool, Some(&out))
            };
            match r {
                Ok(lines) => {
                    log.extend(lines);
                    made = true;
                }
                Err(e) => {
                    result = Err(format!("Couldn't enable {tool}: {e}"));
                    break;
                }
            }
        }
        if result.is_ok() {
            for ((dev, file), tools) in groups {
                let args = edit::AddToolArgs {
                    workspace: if made { out.clone() } else { ws.clone() },
                    from: file,
                    tools: tools.clone(),
                    out: out.clone(),
                    disabled: false,
                    device: dev,
                };
                match edit::add_tool(&args) {
                    Ok(lines) => {
                        log.extend(lines);
                        made = true;
                    }
                    Err(e) => {
                        result = Err(format!("Couldn't add {}: {e}", tools.join(", ")));
                        break;
                    }
                }
            }
        }
        self.output = log.join("\n");
        if let Err(e) = result {
            self.status = if made {
                format!("{e} (the copy {} is part made)", out.display())
            } else {
                e
            };
            return;
        }
        self.tool_fix = None;
        // Reopen there, keeping the method as it is on screen.
        let draft = self.draft.take();
        let selected = self.selected;
        self.workspace_text = out.display().to_string();
        self.open_workspace();
        let opened = self.status.clone();
        if self.loaded.as_ref().is_some_and(|l| l.ws.folder == out) {
            self.draft = draft;
            self.recheck();
            if let Some(i) = selected {
                self.select_step(i);
            }
            let left = self.draft.as_ref().map_or(0, |d| {
                d.findings
                    .iter()
                    .filter(|f| f.level == Level::Error)
                    .count()
            });
            self.status = format!(
                "Made the copy {} and reopened the method there: {}. \
                 Deploy to MM4… puts it on the instrument.",
                out.display(),
                if left == 0 {
                    "MM4 should open it".to_owned()
                } else {
                    format!("{left} problem(s) left")
                }
            );
        } else {
            self.status = format!("Made {}, but reopening failed: {opened}", out.display());
        }
    }

    fn choose_workspace_window(&mut self, ctx: &egui::Context) {
        if self.choose_workspace.is_empty() {
            return;
        }
        let mut open = true;
        let mut pick = None;
        egui::Window::new("Choose a workspace")
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(420.0)
                    .show(ui, |ui| {
                        for p in &self.choose_workspace {
                            let name = p
                                .file_name()
                                .map(|n| n.to_string_lossy())
                                .unwrap_or_default();
                            if ui
                                .button(name.as_ref())
                                .on_hover_text(p.display().to_string())
                                .clicked()
                            {
                                pick = Some(p.clone());
                            }
                        }
                    });
            });
        if let Some(p) = pick {
            self.choose_workspace.clear();
            self.workspace_text = p.display().to_string();
            self.open_workspace();
        } else if !open {
            self.choose_workspace.clear();
        }
    }

    fn deploy_window(&mut self, ctx: &egui::Context) {
        let Some(form) = &mut self.deploy else { return };
        let mut open = true;
        let mut go = None;
        egui::Window::new("Deploy to MM4")
            .open(&mut open)
            .collapsible(false)
            .default_width(560.0)
            .show(ctx, |ui| {
                ui.label(format!(
                    "Copy {} into MM4's Workspaces folder. Only folders Green Jeans made are \
                     written; one already there with this name is moved to gj-replaced, \
                     never deleted.",
                    form.copy
                        .file_name()
                        .map(|n| n.to_string_lossy())
                        .unwrap_or_default()
                ));
                ui.horizontal(|ui| {
                    ui.label("MM4 Workspaces folder");
                    ui.add(egui::TextEdit::singleline(&mut form.to).desired_width(340.0));
                    if ui.button("Browse…").clicked() {
                        if let Some(p) = rfd::FileDialog::new().pick_folder() {
                            form.to = p.display().to_string();
                        }
                    }
                });
                ui.checkbox(
                    &mut form.mm4_closed,
                    "MM4 is closed (it reads workspaces at start and may hold the files)",
                );
                ui.horizontal(|ui| {
                    let ok = !form.to.trim().is_empty();
                    if ui.add_enabled(ok, egui::Button::new("Preview")).clicked() {
                        go = Some(true);
                    }
                    if ui
                        .add_enabled(ok && form.mm4_closed, egui::Button::new("Deploy"))
                        .clicked()
                    {
                        go = Some(false);
                    }
                });
            });
        if let Some(dry_run) = go {
            let args = edit::DeployArgs {
                copies: vec![form.copy.clone()],
                to: PathBuf::from(form.to.trim()),
                retire: Vec::new(),
                dry_run,
            };
            match edit::deploy(&args) {
                Ok(lines) => {
                    self.output = lines.join("\n");
                    if dry_run {
                        self.status = "Deploy preview below.".into();
                    } else {
                        self.status = format!("Deployed to {}.", args.to.display());
                        self.deploy = None;
                    }
                }
                Err(e) => self.status = format!("Not deployed: {e}"),
            }
        } else if !open {
            self.deploy = None;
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
                d.changed();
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
                            let StepEdit {
                                fields, choices, ..
                            } = edit;
                            for (fi, (key, ty, text)) in fields.iter_mut().enumerate() {
                                ui.label(key.as_str());
                                ui.label(RichText::new(ty.as_str()).small().weak());
                                let list = choices.get(fi).and_then(Option::as_ref);
                                if ty == "Boolean" {
                                    let mut on = text.eq_ignore_ascii_case("true");
                                    if ui.checkbox(&mut on, "").changed() {
                                        *text = if on { "True" } else { "False" }.into();
                                    }
                                } else if let Some(list) = list {
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            egui::TextEdit::singleline(text).desired_width(180.0),
                                        );
                                        ui.menu_button("▾", |ui| {
                                            if list.is_empty() {
                                                ui.label("Nothing to choose from here");
                                            }
                                            egui::ScrollArea::vertical().max_height(320.0).show(
                                                ui,
                                                |ui| {
                                                    for c in list {
                                                        if ui
                                                            .selectable_label(c == text, c.as_str())
                                                            .clicked()
                                                        {
                                                            text.clone_from(c);
                                                            ui.close();
                                                        }
                                                    }
                                                },
                                            );
                                        })
                                        .response
                                        .on_hover_text("Choose from this workspace");
                                    });
                                } else {
                                    ui.add(egui::TextEdit::singleline(text).desired_width(220.0));
                                }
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
                    d.changed();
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
                        d.changed();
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
                    d.changed();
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
            let copy = self
                .loaded
                .as_ref()
                .map(|l| l.ws.folder.clone())
                .filter(|f| f.join("gj-changes.txt").is_file());
            if ui
                .add_enabled(copy.is_some(), egui::Button::new("Deploy to MM4…"))
                .on_disabled_hover_text("Only workspace copies Green Jeans made can be deployed")
                .clicked()
            {
                if let Some(copy) = copy {
                    let to = if Path::new(VM_WORKSPACES).is_dir() {
                        VM_WORKSPACES.to_owned()
                    } else {
                        String::new()
                    };
                    self.deploy = Some(DeployForm {
                        copy,
                        to,
                        mm4_closed: false,
                    });
                }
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
        Fix::AddTool { tool, .. } => {
            if ui
                .button(format!("Add {tool} in a workspace copy…"))
                .clicked()
            {
                out = Some((fix.clone(), None));
            }
        }
        Fix::EnableTool { tool, .. } => {
            if ui
                .button(format!("Enable {tool} in a workspace copy…"))
                .clicked()
            {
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

/// Choose each missing head's source: the same name, preferring another
/// workspace's current config over a `.bak` or this workspace's own.
fn pick_defaults(tf: &mut ToolFix, ws: &Path) {
    for r in tf.rows.iter_mut().filter(|r| !r.enable) {
        r.pick = (0..tf.sources.len())
            .filter(|&i| tf.sources[i].0 == r.device && tf.sources[i].3 == r.tool)
            .min_by_key(|&i| {
                let f = &tf.sources[i].1;
                (f.starts_with(ws), f.extension().is_some_and(|x| x == "bak"))
            });
    }
}

/// `base`, or `base 2`, `base 3`, … beside the workspace if that's taken.
fn unique_name(ws: &Path, base: &str) -> String {
    let Some(parent) = ws.parent() else {
        return base.to_owned();
    };
    let mut name = base.to_owned();
    let mut n = 2;
    while parent.join(&name).exists() {
        name = format!("{base} {n}");
        n += 1;
    }
    name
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
        let ctx = ui.ctx().clone();
        self.mm4.tick(&ctx);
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
        if self.mode == Mode::Lynx {
            egui::CentralPanel::default().show(ui, |ui| {
                let action = match &self.loaded {
                    Some(l) => self.lynx.ui(ui, l),
                    None => {
                        ui.label("Open a workspace to see its instrument configuration.");
                        None
                    }
                };
                if let Some(a) = action {
                    self.lynx_action(a);
                }
            });
            let ctx = ui.ctx().clone();
            self.choose_workspace_window(&ctx);
            self.deploy_window(&ctx);
            return;
        }
        egui::Panel::left("methods")
            .resizable(true)
            .default_size(300.0)
            .show(ui, |ui| {
                self.method_list(ui);
            });
        if self.mm4.open {
            let open_ws = self.loaded.as_ref().map(|l| l.ws.name.clone());
            egui::Panel::right("mm4")
                .resizable(true)
                .default_size(320.0)
                .show(ui, |ui| {
                    self.mm4.ui(ui, open_ws.as_deref());
                });
        }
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
            if self.draft.is_some() {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.view, View::Steps, "Steps");
                    ui.selectable_value(&mut self.view, View::Text, "Text")
                        .on_hover_text("The method as a recipe: edit it as text");
                    ui.selectable_value(&mut self.view, View::Worktable, "Worktable");
                });
                ui.add_space(4.0);
            }
            match self.view {
                View::Steps => self.step_list(ui),
                View::Text => self.recipe_view(ui),
                View::Worktable => self.worktable_view(ui),
            }
        });
        let ctx = ui.ctx().clone();
        self.step_keys(&ctx);
        self.tool_fix_window(&ctx);
        self.choose_workspace_window(&ctx);
        self.deploy_window(&ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type R = Result<(), Box<dyn std::error::Error>>;

    fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            let name = e.file_name();
            if name.to_string_lossy().starts_with("._") {
                continue;
            }
            if e.file_type()?.is_dir() {
                copy_tree(&e.path(), &to.join(&name))?;
            } else {
                std::fs::copy(e.path(), to.join(&name))?;
            }
        }
        Ok(())
    }

    fn data(rel: &str) -> Option<PathBuf> {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .join(rel);
        p.exists().then_some(p)
    }

    fn scratch(name: &str) -> std::io::Result<PathBuf> {
        let d = std::env::temp_dir().join(format!("gj-app-test-{name}-{}", std::process::id()));
        if d.exists() {
            std::fs::remove_dir_all(&d)?;
        }
        std::fs::create_dir_all(&d)?;
        Ok(d)
    }

    fn tool_errors(app: &GreenJeans) -> usize {
        app.draft.as_ref().map_or(0, |d| {
            d.findings
                .iter()
                .filter(|f| f.what == "tool" && f.level == Level::Error)
                .count()
        })
    }

    fn open(ws: &Path, method: &str) -> GreenJeans {
        GreenJeans::new(crate::Start {
            workspace: Some(ws.display().to_string()),
            method: Some(method.into()),
            ..Default::default()
        })
    }

    /// A copy of the 96SV workspace without its 96SV head: the window
    /// offers LO111 MagTool's 96SV and makes a copy with it.
    #[test]
    fn adds_a_missing_head_from_another_config() -> R {
        let (Some(ws), Some(other)) = (
            data("test-workspaces/LO491 gj 96SV"),
            data("target/LO111 MagTool/Configuration/Lynx.config"),
        ) else {
            return Ok(());
        };
        let dir = scratch("add")?;
        copy_tree(&ws, &dir.join("LO491"))?;
        edit::remove_component(&dir.join("LO491"), "Lynx", "96SV", None)
            .map_err(|e| e.to_string())?;
        std::fs::copy(other, dir.join("Lynx.config"))?;
        let mut app = open(&dir.join("LO491"), "IMCStips_1mL gj fixed.met");
        assert!(tool_errors(&app) > 0);
        app.open_tool_fix();
        let tf = app.tool_fix.as_mut().ok_or("no window")?;
        assert_eq!(tf.rows.len(), 1);
        assert_eq!(tf.rows[0].tool, "96SV");
        assert!(!tf.rows[0].enable);
        let picked = tf.rows[0]
            .pick
            .and_then(|i| tf.sources.get(i))
            .ok_or("no default source")?;
        assert_eq!(picked.3, "96SV");
        assert!(tf.out_name.ends_with("gj 96SV"), "{}", tf.out_name);
        let out = dir.join(&tf.out_name);
        app.apply_tool_fix();
        assert!(out.join("gj-changes.txt").is_file(), "{}", app.status);
        assert_eq!(app.loaded.as_ref().map(|l| l.ws.folder.clone()), Some(out));
        assert_eq!(tool_errors(&app), 0, "{}", app.status);
        assert!(app.tool_fix.is_none());
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    /// The head is there but disabled: enable it in a copy.
    #[test]
    fn enables_a_disabled_head() -> R {
        let Some(ws) = data("test-workspaces/LO491 gj 96SV") else {
            return Ok(());
        };
        let dir = scratch("enable")?;
        copy_tree(&ws, &dir.join("off"))?;
        edit::change_component(
            &dir.join("off"),
            "Lynx",
            "96SV",
            &[("Enabled".into(), "false".into())],
            None,
        )
        .map_err(|e| e.to_string())?;
        let mut app = open(&dir.join("off"), "IMCStips_1mL gj fixed.met");
        assert!(tool_errors(&app) > 0);
        app.open_tool_fix();
        let tf = app.tool_fix.as_ref().ok_or("no window")?;
        assert!(tf.rows.iter().all(|r| r.enable));
        app.apply_tool_fix();
        assert_eq!(tool_errors(&app), 0, "{}", app.status);
        // The method opens clean there, labware included.
        let errors = app.draft.as_ref().map_or(99, |d| {
            d.findings
                .iter()
                .filter(|f| f.level == Level::Error)
                .count()
        });
        assert_eq!(errors, 0, "{}", app.status);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    /// LO491's original IMCStips is written for 96ST; the window can move
    /// it to the 96SV head the 96SV workspace has, without a copy.
    #[test]
    fn moves_a_method_to_the_head_the_workspace_has() -> R {
        let (Some(ws), Some(orig)) = (
            data("test-workspaces/LO491 gj 96SV"),
            data("target/MethodManager4/Workspaces/LO491/Methods/IMCStips_1mL.met"),
        ) else {
            return Ok(());
        };
        let dir = scratch("move")?;
        copy_tree(&ws, &dir.join("ws"))?;
        std::fs::copy(orig, dir.join("ws/Methods/old.met"))?;
        // Learn 96SV commands from LO111 too.
        if let Some(lo111) = data("test-workspaces/LO111 gj gripper") {
            copy_tree(&lo111, &dir.join("LO111"))?;
        }
        let mut app = open(&dir.join("ws"), "old.met");
        assert!(tool_errors(&app) > 0);
        app.open_tool_fix();
        let tf = app.tool_fix.as_mut().ok_or("no window")?;
        assert!(
            tf.rows[0].heads.contains(&"96SV".to_owned()),
            "{:?}",
            tf.rows[0].heads
        );
        tf.rows[0].instead = Some("96SV".into());
        app.apply_tool_fix();
        assert!(app.tool_fix.is_none(), "{}", app.status);
        // Only Set Tip Type has no 96SV version.
        let left: Vec<_> = app.draft.as_ref().map_or(Vec::new(), |d| {
            d.findings
                .iter()
                .filter(|f| f.what == "tool")
                .map(|f| f.message.clone())
                .collect()
        });
        assert!(left.iter().all(|m| m.contains("Set Tip Type")), "{left:?}");
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
