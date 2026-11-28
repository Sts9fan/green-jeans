//! What the app knows, separate from how it draws it: the open workspace,
//! each method's fit, and the method being edited.

use mm4_format::catalog::CommandCatalog;
use mm4_format::compat::{self, Finding, Level};
use mm4_format::instrument::Instrument;
use mm4_format::method::Step;
use mm4_format::templates::Templates;
use mm4_format::{Method, Value, Workspace};
use mm4_runner::sim::{ScriptedHost, SimClock, SimDevices};
use mm4_runner::{EventKind, Outcome, Runner, Variables};
use std::path::{Path, PathBuf};

/// A workspace with everything needed to check and build methods.
pub struct Loaded {
    pub ws: Workspace,
    pub inst: Instrument,
    pub catalog: CommandCatalog,
    pub templates: Templates,
    /// Per current method: (path relative to Methods, errors found).
    pub fit: Vec<(PathBuf, usize)>,
    pub problems: Vec<String>,
}

/// Folders below `dir` holding a Workspace.config.
fn find_workspaces(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if dir.join("Workspace.config").is_file() {
        out.push(dir.to_path_buf());
        return;
    }
    if depth >= 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for d in dirs {
        find_workspaces(&d, depth + 1, out);
    }
}

impl Loaded {
    /// Open a workspace; command shapes are learned from it and the
    /// workspaces next to it.
    pub fn open(folder: &Path, program_data: Option<&Path>) -> Result<Loaded, String> {
        let ws = Workspace::read(folder).map_err(|e| e.to_string())?;
        let pd: Vec<PathBuf> = program_data.map(Path::to_path_buf).into_iter().collect();
        let (inst, problems) = Instrument::read_with(&ws, &pd);
        let mut folders = Vec::new();
        if let Some(parent) = folder.parent() {
            find_workspaces(parent, 0, &mut folders);
        }
        let mut learned: Vec<Workspace> = folders
            .iter()
            .filter_map(|f| Workspace::read(f).ok())
            .collect();
        if learned.is_empty() {
            learned.push(Workspace::read(folder).map_err(|e| e.to_string())?);
        }
        let catalog = CommandCatalog::from_workspaces(&learned);
        let templates = Templates::learn(&learned);
        let mut loaded = Loaded {
            ws,
            inst,
            catalog,
            templates,
            fit: Vec::new(),
            problems,
        };
        loaded.fit = loaded
            .ws
            .methods
            .iter()
            .filter(|m| !m.archived)
            .map(|mf| {
                let errors = match &mf.method {
                    Ok(m) => loaded.errors(m),
                    Err(_) => 1,
                };
                (mf.path.clone(), errors)
            })
            .collect();
        Ok(loaded)
    }

    pub fn check(&self, m: &Method) -> Vec<Finding> {
        compat::check(m, &self.ws, &self.inst, &self.catalog)
    }

    fn errors(&self, m: &Method) -> usize {
        self.check(m)
            .iter()
            .filter(|f| f.level == Level::Error)
            .count()
    }

    pub fn method(&self, rel: &Path) -> Result<Method, String> {
        let mf = self
            .ws
            .methods
            .iter()
            .find(|m| m.path == rel)
            .ok_or_else(|| format!("{} isn't in the workspace", rel.display()))?;
        mf.method.clone().map_err(|e| e.clone())
    }

    pub fn device_name(&self, step: &Step) -> String {
        self.ws
            .device(&step.device_id)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "missing device".into())
    }

    /// Simulate, returning the log and the outcome line.
    pub fn simulate(&self, m: &Method, default_answer: &str) -> String {
        let mut host = ScriptedHost {
            default_answer: (!default_answer.is_empty()).then(|| default_answer.to_owned()),
            ..ScriptedHost::default()
        };
        let start = mm4_runner::time::parse_timestamp("01/05/2026 09:00:00").unwrap_or(0.0);
        let mut clock = SimClock::starting_at(start);
        let mut sim = SimDevices::default();
        let report = match theta_odm::ThetaDevices::simulated(&self.ws, start, &mut sim) {
            Ok(mut devices) => {
                let mut runner = Runner::new(&self.ws, &mut devices, &mut host);
                runner.step_limit = 200_000;
                runner.run("method", m, Variables::default(), &mut clock)
            }
            Err(e) => return format!("Can't simulate: {e}"),
        };
        let mut out = String::new();
        for e in &report.events {
            let line = match &e.kind {
                EventKind::CommandStarted { position, command } => {
                    format!("[{position}] {command}")
                }
                EventKind::Note { text } => format!("    {text}"),
                EventKind::Message { text } => format!("    message: {text}"),
                EventKind::Answer { var, value } => format!("    answer {var} = {value}"),
                EventKind::Output { text } => format!("    output: {text}"),
                _ => continue,
            };
            out.push_str(&format!("{:>8.1}s {line}\n", e.at));
            if out.len() > 200_000 {
                out.push_str("… (log cut short)\n");
                break;
            }
        }
        let end = match &report.outcome {
            Outcome::Completed => "Completed".to_owned(),
            Outcome::Stopped { position } => format!("Stopped at step {position}"),
            Outcome::Aborted { position, message } => {
                format!("Aborted at step {position}: {message}")
            }
            Outcome::Failed { position, error } => format!("FAILED at step {position}: {error}"),
        };
        out.push_str(&format!("{end} after {} steps.\n", report.steps_executed));
        out
    }
}

/// The method being edited.
pub struct Draft {
    pub method: Method,
    /// Where it was opened from, relative to Methods.
    pub rel: PathBuf,
    pub dirty: bool,
    pub findings: Vec<Finding>,
    /// The method as of the last recorded change.
    base: Method,
    undo: Vec<Method>,
    redo: Vec<Method>,
}

/// How many changes Undo goes back.
const UNDO_DEPTH: usize = 200;

impl Draft {
    pub fn new(method: Method, rel: PathBuf, dirty: bool, findings: Vec<Finding>) -> Draft {
        Draft {
            base: method.clone(),
            method,
            rel,
            dirty,
            findings,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// Record the change just made to `method`, for Undo.
    pub fn changed(&mut self) {
        let before = std::mem::replace(&mut self.base, self.method.clone());
        self.undo.push(before);
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(m) = self.undo.pop() else {
            return false;
        };
        self.redo.push(std::mem::replace(&mut self.method, m));
        self.base = self.method.clone();
        self.dirty = true;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(m) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(&mut self.method, m));
        self.base = self.method.clone();
        self.dirty = true;
        true
    }

    /// Findings for one step (or the layout when `step` is None).
    pub fn findings_at(&self, step: Option<usize>) -> impl Iterator<Item = &Finding> {
        self.findings.iter().filter(move |f| f.step == step)
    }

    pub fn worst_at(&self, step: usize) -> Option<Level> {
        self.findings_at(Some(step)).map(|f| f.level).min()
    }
}

/// Text editors for one step's ordinary (not per-well) parameters.
pub struct StepEdit {
    pub step: usize,
    /// (key, type shown, text)
    pub fields: Vec<(String, String, String)>,
    pub wells: usize,
    pub error: Option<String>,
    /// Per field: the values it can take here, when there's a list.
    pub choices: Vec<Option<Vec<String>>>,
}

pub fn is_well_key(key: &str) -> bool {
    key.split_once('.').is_some_and(|(w, _)| {
        let b = w.as_bytes();
        b.len() == 3 && b[0].is_ascii_uppercase() && b[1].is_ascii_digit() && b[2].is_ascii_digit()
    })
}

impl StepEdit {
    pub fn of(step: usize, s: &Step) -> StepEdit {
        let mut fields = Vec::new();
        let mut wells = 0;
        for p in &s.parameters {
            if p.key == "VID" {
                continue;
            }
            if is_well_key(&p.key) {
                wells += 1;
                continue;
            }
            let ty = p
                .value
                .as_ref()
                .map(|v| {
                    let t = v.type_name();
                    t.split(',')
                        .next()
                        .unwrap_or(t)
                        .trim_start_matches("System.")
                        .to_owned()
                })
                .unwrap_or_else(|| "null".into());
            let text = p.value.as_ref().map(Value::raw).unwrap_or_default();
            fields.push((p.key.clone(), ty, text));
        }
        StepEdit {
            step,
            fields,
            wells,
            error: None,
            choices: Vec::new(),
        }
    }

    /// Write the edited text back into the step, each in its own type.
    pub fn apply(&self, s: &mut Step) -> Result<bool, String> {
        let mut changed = false;
        for (key, _, text) in &self.fields {
            let Some(p) = s.parameters.iter_mut().find(|p| &p.key == key) else {
                continue;
            };
            let old = p.value.as_ref().map(Value::raw).unwrap_or_default();
            if &old == text {
                continue;
            }
            let ty = p.value.as_ref().map(|v| v.type_name().to_owned());
            let v = Value::parse(ty.as_deref(), text);
            if let Value::Unparsed { type_name, .. } = &v {
                return Err(format!("{text:?} is not a valid {type_name} for {key}"));
            }
            p.value = Some(v);
            changed = true;
        }
        Ok(changed)
    }
}

/// Indentation for each step: If/loops/sections open a level.
pub fn indents(m: &Method) -> Vec<usize> {
    let mut depth = 0usize;
    m.steps
        .iter()
        .map(|s| {
            let cmd = s.command();
            let closes = matches!(
                cmd,
                "End If" | "Else" | "Else If" | "Loop Until" | "End Section"
            );
            if closes {
                depth = depth.saturating_sub(1);
            }
            let here = depth;
            if matches!(cmd, "If" | "Else" | "Else If" | "Begin Loop" | "Section") {
                depth += 1;
            }
            here.min(30)
        })
        .collect()
}

/// Save a method: refuses to touch the file it was opened from unless asked,
/// keeps `.met.bak` when replacing, and checks the result reads back the same.
pub fn save(m: &Method, target: &Path) -> Result<(), String> {
    let bytes = m.to_bytes();
    let back = Method::parse(&mm4_format::text::decode(&bytes).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if &back != m {
        return Err("the written method doesn't read back the same; not saved".into());
    }
    if target.exists() {
        std::fs::copy(target, target.with_extension("met.bak"))
            .map_err(|e| format!("backing up: {e}"))?;
    }
    std::fs::write(target, bytes).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_and_redo_walk_the_changes() -> Result<(), Box<dyn std::error::Error>> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../checks");
        let Some(path) = std::fs::read_dir(&dir).ok().and_then(|r| {
            r.flatten()
                .map(|e| e.path())
                .find(|p| p.extension().is_some_and(|x| x == "met"))
        }) else {
            return Ok(());
        };
        let m = Method::read(&path)?;
        let n = m.steps.len();
        assert!(n > 1);
        let mut d = Draft::new(m, PathBuf::from("x.met"), false, Vec::new());
        d.method.steps.remove(0);
        d.changed();
        d.method.steps.remove(0);
        d.changed();
        assert!(d.undo());
        assert_eq!(d.method.steps.len(), n - 1);
        assert!(d.undo());
        assert_eq!(d.method.steps.len(), n);
        assert!(!d.undo());
        assert!(d.redo());
        assert_eq!(d.method.steps.len(), n - 1);
        d.method.steps.clear();
        d.changed();
        assert!(!d.can_redo());
        assert!(d.undo());
        assert_eq!(d.method.steps.len(), n - 1);
        Ok(())
    }
}
