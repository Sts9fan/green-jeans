//! The MM4 status panel: what the MM4 on the instrument PC is doing, read
//! through its remote API (its TCP server must be on). Read-only: nothing
//! here starts, stops or changes anything.

use crate::theme;
use eframe::egui::{self, Color32, RichText};
use mm4_remote::{AppState, Client, LastResult, MethodState, Reply};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

const RED: Color32 = Color32::from_rgb(200, 70, 60);
const AMBER: Color32 = Color32::from_rgb(200, 140, 40);
const GREEN: Color32 = Color32::from_rgb(46, 140, 100);
const GREY: Color32 = Color32::from_rgb(150, 165, 170);

/// How often to ask MM4 when refreshing by itself.
const EVERY: Duration = Duration::from_secs(5);

/// One look at MM4.
#[derive(Clone)]
pub struct Snapshot {
    pub app: Reply,
    pub method: Reply,
    pub last: Reply,
}

pub struct Panel {
    pub open: bool,
    pub host: String,
    pub port: String,
    pub auto: bool,
    pending: Option<Receiver<Result<Snapshot, String>>>,
    asked: Option<Instant>,
    pub snap: Option<Snapshot>,
    pub error: Option<String>,
    checked: Option<Instant>,
}

/// Where the MM4 host is remembered between runs.
fn host_file() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library/Application Support/green-jeans/mm4-host.txt"))
}

impl Default for Panel {
    fn default() -> Self {
        let saved = host_file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .unwrap_or_default();
        let (host, port) = match saved.trim().rsplit_once(':') {
            Some((h, p)) if p.parse::<u16>().is_ok() => (h.to_owned(), p.to_owned()),
            _ => (
                saved.trim().to_owned(),
                mm4_remote::DEFAULT_PORT.to_string(),
            ),
        };
        let host = std::env::var("GJ_MM4_HOST").unwrap_or(host);
        Panel {
            open: false,
            host,
            port,
            auto: false,
            pending: None,
            asked: None,
            snap: None,
            error: None,
            checked: None,
        }
    }
}

impl Panel {
    /// Point at `HOST[:PORT]`, open the panel and look now.
    pub fn connect_to(&mut self, target: &str, ctx: Option<&egui::Context>) {
        match target.rsplit_once(':') {
            Some((h, p)) if p.parse::<u16>().is_ok() => {
                self.host = h.to_owned();
                self.port = p.to_owned();
            }
            _ => self.host = target.to_owned(),
        }
        self.open = true;
        self.auto = true;
        self.ask(ctx);
    }

    /// Ask MM4 in the background (unless a question is already out).
    fn ask(&mut self, ctx: Option<&egui::Context>) {
        if self.pending.is_some() || self.host.trim().is_empty() {
            return;
        }
        let host = self.host.trim().to_owned();
        let port = self.port.trim().parse().unwrap_or(mm4_remote::DEFAULT_PORT);
        if let Some(f) = host_file() {
            if let Some(d) = f.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(f, format!("{host}:{port}"));
        }
        let (tx, rx) = channel();
        let ctx = ctx.cloned();
        std::thread::spawn(move || {
            let look = || -> Result<Snapshot, String> {
                let mut c = Client::new(&host, port).map_err(|e| e.to_string())?;
                c.timeout = Duration::from_secs(3);
                Ok(Snapshot {
                    app: c.application_state().map_err(|e| e.to_string())?,
                    method: c.method_state().map_err(|e| e.to_string())?,
                    last: c.last_method_result().map_err(|e| e.to_string())?,
                })
            };
            let _ = tx.send(look());
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
        self.pending = Some(rx);
        self.asked = Some(Instant::now());
    }

    /// Collect answers and ask again when it's time. Call every frame.
    pub fn tick(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.pending {
            if let Ok(r) = rx.try_recv() {
                self.pending = None;
                self.checked = Some(Instant::now());
                match r {
                    Ok(s) => {
                        self.snap = Some(s);
                        self.error = None;
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }
        if self.auto {
            let due = self.asked.is_none_or(|t| t.elapsed() >= EVERY);
            if due {
                self.ask(Some(ctx));
            }
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    /// The light for the top bar: colour and a word.
    pub fn light(&self) -> (Color32, &'static str) {
        if self.error.is_some() {
            return (RED, "unreachable");
        }
        let Some(s) = &self.snap else {
            return (GREY, "not checked");
        };
        let a = s.app.app;
        if a.has(AppState::ESTOP_ENGAGED) {
            (RED, "E-STOP")
        } else if s.method.method_state == MethodState::ErrorPaused
            || a.has(AppState::METHOD_ERROR_PAUSED)
        {
            (RED, "error pause")
        } else if a.has(AppState::APPLICATION_BLOCKED) {
            (AMBER, "waiting")
        } else if s.method.method_state == MethodState::Busy {
            (GREEN, "running")
        } else if s.method.method_state == MethodState::Paused {
            (AMBER, "paused")
        } else if a.has(AppState::SIMULATION_MODE) {
            (AMBER, "Test mode")
        } else if a.has(AppState::DEVICES_READY) {
            (GREEN, "ready")
        } else {
            (AMBER, "not ready")
        }
    }

    /// The panel. `open_workspace` is the workspace open in Green Jeans,
    /// to compare with MM4's.
    pub fn ui(&mut self, ui: &mut egui::Ui, open_workspace: Option<&str>) {
        ui.horizontal(|ui| {
            ui.heading("MM4");
            let (c, word) = self.light();
            ui.label(RichText::new("●").color(c).size(18.0));
            ui.label(RichText::new(word).color(c).strong());
        });
        ui.label(
            RichText::new("Read-only view of MM4 on the instrument PC, through its remote API.")
                .small()
                .weak(),
        );
        ui.add_space(4.0);
        let mut ask = false;
        theme::card().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label("PC");
                ui.add(
                    egui::TextEdit::singleline(&mut self.host)
                        .hint_text("IP or name, e.g. 10.211.55.3")
                        .desired_width(150.0),
                );
                ui.label("port");
                ui.add(egui::TextEdit::singleline(&mut self.port).desired_width(52.0));
            });
            ui.horizontal(|ui| {
                let busy = self.pending.is_some();
                if ui
                    .add_enabled(
                        !busy && !self.host.trim().is_empty(),
                        egui::Button::new("Check now"),
                    )
                    .clicked()
                {
                    ask = true;
                }
                ui.checkbox(&mut self.auto, "Every 5 s");
                if busy {
                    ui.spinner();
                }
            });
        });
        if ask {
            let ctx = ui.ctx().clone();
            self.ask(Some(&ctx));
        }
        ui.add_space(6.0);
        if let Some(e) = &self.error {
            theme::card().show(ui, |ui| {
                ui.label(RichText::new("Can't reach MM4").color(RED).strong());
                ui.label(e);
                ui.label(
                    RichText::new(
                        "Is MM4 running with its TCP server switched on (port 47000)? \
                         Is the PC's firewall letting the port through? See notes/remote-test-checklist.md.",
                    )
                    .small(),
                );
            });
            ui.add_space(6.0);
        }
        let Some(s) = self.snap.clone() else {
            if self.error.is_none() {
                ui.label("Enter the PC running MM4 and Check now.");
            }
            return;
        };
        theme::card().show(ui, |ui| {
            egui::Grid::new("mm4-state")
                .num_columns(2)
                .spacing([10.0, 4.0])
                .show(ui, |ui| {
                    ui.label("Workspace");
                    let ws = if s.app.item.is_empty() {
                        "(none loaded)"
                    } else {
                        s.app.item.as_str()
                    };
                    ui.label(RichText::new(ws).strong());
                    ui.end_row();
                    if !s.app.result.is_empty() {
                        ui.label("Worktables");
                        ui.label(&s.app.result);
                        ui.end_row();
                    }
                    ui.label("State");
                    let flags = s.app.app.describe();
                    ui.label(if flags.is_empty() {
                        "idle".to_owned()
                    } else {
                        flags.join(", ")
                    });
                    ui.end_row();
                    ui.label("Method");
                    ui.label(method_text(&s.method));
                    ui.end_row();
                    ui.label("Last run");
                    ui.label(last_text(&s.last));
                    ui.end_row();
                });
        });
        // Things worth saying out loud.
        let a = s.app.app;
        let mut notes: Vec<(Color32, String)> = Vec::new();
        if a.has(AppState::ESTOP_ENGAGED) {
            notes.push((RED, "The emergency stop is engaged.".into()));
        }
        if a.has(AppState::APPLICATION_BLOCKED) {
            notes.push((
                AMBER,
                "MM4 is waiting for someone (a dialog is open).".into(),
            ));
        }
        if a.has(AppState::SIMULATION_MODE) {
            notes.push((
                AMBER,
                "Test mode: MM4 won't run methods on the hardware.".into(),
            ));
        } else if !a.has(AppState::DEVICES_READY) && a.has(AppState::WORKSPACE_LOADED) {
            notes.push((AMBER, "Devices aren't initialized yet.".into()));
        }
        if let Some(open) = open_workspace {
            if !s.app.item.is_empty() && s.app.item != open {
                notes.push((
                    AMBER,
                    format!(
                        "MM4 has \"{}\" open; Green Jeans has \"{open}\".",
                        s.app.item
                    ),
                ));
            }
        }
        for (c, n) in notes {
            ui.label(RichText::new(n).color(c));
        }
        if let Some(t) = self.checked {
            ui.label(
                RichText::new(format!("Checked {} s ago.", t.elapsed().as_secs()))
                    .small()
                    .weak(),
            );
        }
    }
}

fn method_text(r: &Reply) -> String {
    let what = match r.method_state {
        MethodState::NoActiveMethod => "none running",
        MethodState::Busy => "running",
        MethodState::Paused => "paused",
        MethodState::ErrorPaused => "PAUSED ON AN ERROR",
        MethodState::Unknown => "unknown",
    };
    if r.result.is_empty() {
        what.to_owned()
    } else {
        // Concurrent methods are joined with ';' and '|'.
        format!(
            "{what}: {}",
            r.result.replace('|', " › ").replace(';', "\n")
        )
    }
}

fn last_text(r: &Reply) -> String {
    let how = match r.last_result {
        LastResult::None => "none yet",
        LastResult::Success => "completed",
        LastResult::Interrupted => "interrupted",
        LastResult::Error => "ended with an error",
    };
    if r.result.is_empty() {
        how.to_owned()
    } else {
        format!("{how} — {}", r.result)
    }
}
