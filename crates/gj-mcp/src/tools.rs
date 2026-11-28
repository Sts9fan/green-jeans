//! The tools and the session they share.

use mm4_format::catalog::CommandCatalog;
use mm4_format::compat::{self, Level};
use mm4_format::instrument::Instrument;
use mm4_format::method::Step;
use mm4_format::templates::Templates;
use mm4_format::{Method, Value, Workspace};
use mm4_runner::sim::{ScriptedHost, SimClock, SimDevices};
use mm4_runner::{EventKind, Outcome, Runner, Variables};
use serde_json::{json, Value as Json};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

type ToolResult = Result<String, String>;

/// Most steps a method may grow to through these tools.
const MAX_STEPS: usize = 5000;

struct Open {
    ws: Workspace,
    inst: Instrument,
    catalog: CommandCatalog,
    templates: Templates,
}

/// A method being edited.
struct Draft {
    method: Method,
    /// Where it came from (None for a new method).
    path: Option<PathBuf>,
}

/// Everything the tools share in one session.
#[derive(Default)]
pub struct Session {
    open: Option<Open>,
    drafts: BTreeMap<String, Draft>,
    /// When set, every draft is written here as `<name>.met` whenever it
    /// changes, so an app can show it live (GJ_DRAFT_DIR).
    pub draft_dir: Option<PathBuf>,
}

/// A draft name as a safe file name.
fn file_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " -_.()".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let clean = clean.trim().trim_start_matches('.').to_owned();
    if clean.is_empty() {
        "draft".into()
    } else {
        clean
    }
}

fn schema(props: Json, required: &[&str]) -> Json {
    json!({ "type": "object", "properties": props, "required": required })
}

/// The tool list for tools/list.
pub fn list() -> Json {
    let s = |d: &str| json!({ "type": "string", "description": d });
    let params = json!({ "type": "object", "description": "Parameter values by key, as text (e.g. {\"Duration\": \"5\"}); each is converted to the parameter's own type.", "additionalProperties": { "type": "string" } });
    json!([
        { "name": "open_workspace", "description": "Open an MM4 workspace folder and learn its commands from its methods (and those of learn_from workspaces). Returns its devices, tools, worktable and lists.",
          "inputSchema": schema(json!({ "path": s("Workspace folder (has Workspace.config)."),
            "program_data": { "type": "array", "items": { "type": "string" }, "description": "MM4 ProgramData folders with shared lists (DDX.TipboxType.config…). Found from the workspace when left out." },
            "learn_from": { "type": "array", "items": { "type": "string" }, "description": "More workspace folders (or folders of workspaces) to learn command shapes from." } }), &["path"]) },
        { "name": "list_methods", "description": "The workspace's methods with their step counts.", "inputSchema": schema(json!({}), &[]) },
        { "name": "read_method", "description": "A method's steps: position (from 0), device, command, enabled, parameters (per-well ones summarised). Give a saved method's path or an open draft's name.",
          "inputSchema": schema(json!({ "method": s("Path relative to Methods/, or a draft name.") }), &["method"]) },
        { "name": "list_commands", "description": "Commands each workspace device can run, from real methods, with how often they're used.",
          "inputSchema": schema(json!({ "device": s("Only this device (e.g. Logic, Lynx).") }), &[]) },
        { "name": "describe_command", "description": "One command's parameters in MM4's order: type, usual value and examples. Use before add_step.",
          "inputSchema": schema(json!({ "device": s("Workspace device name, e.g. Logic or Lynx."), "command": s("Command as MM4 names it, e.g. If, Wait, Aspirate(VVP96).") }), &["device", "command"]) },
        { "name": "new_method", "description": "Start a new empty method draft.",
          "inputSchema": schema(json!({ "name": s("Draft name; also the default file name."), "description": s("What the method does.") }), &["name"]) },
        { "name": "open_method", "description": "Open a saved method as a draft to edit.",
          "inputSchema": schema(json!({ "path": s("Path relative to Methods/."), "name": s("Draft name (default: the file name).") }), &["path"]) },
        { "name": "add_step", "description": "Add a step built from the command's template: every parameter at its usual value, then params applied.",
          "inputSchema": schema(json!({ "method": s("Draft name."), "device": s("Device name."), "command": s("Command name."), "params": params,
            "at": { "type": "integer", "description": "Position to insert at (from 0); default: the end." } }), &["method", "device", "command"]) },
        { "name": "set_params", "description": "Change parameters of one step.",
          "inputSchema": schema(json!({ "method": s("Draft name."), "step": { "type": "integer" }, "params": params }), &["method", "step", "params"]) },
        { "name": "remove_step", "description": "Remove one step.",
          "inputSchema": schema(json!({ "method": s("Draft name."), "step": { "type": "integer" } }), &["method", "step"]) },
        { "name": "set_enabled", "description": "Enable or disable one step.",
          "inputSchema": schema(json!({ "method": s("Draft name."), "step": { "type": "integer" }, "enabled": { "type": "boolean" } }), &["method", "step", "enabled"]) },
        { "name": "check_method", "description": "Will MM4 open it in this workspace? Every missing device, tool, location, labware or broken block, with the steps affected.",
          "inputSchema": schema(json!({ "method": s("Draft name or saved path.") }), &["method"]) },
        { "name": "simulate_method", "description": "Run the method on the simulator (devices only log; time is virtual) and return the log.",
          "inputSchema": schema(json!({ "method": s("Draft name or saved path."),
            "answers": { "type": "object", "additionalProperties": { "type": "string" }, "description": "User Input answers by variable." },
            "default_answer": s("Answer for any other prompt."),
            "set": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Variables to set first." } }), &["method"]) },
        { "name": "method_as_recipe", "description": "A method as a recipe: plain text, one `Command @Device` line per step and `key = value` lines for parameters that differ from the usual. Easiest way to read or rewrite a whole method; edit it and give it back with recipe_to_draft. Format: '# Green Jeans recipe 1', optional 'name = …' / 'description = …', then steps; `(off)` disables a step; `- key` removes a parameter; a parameter the command doesn't have needs its type: `key [String] = …`; step numbers (`3.`) and indentation are ignored.",
          "inputSchema": schema(json!({ "method": s("Draft name or saved path."), "full": { "type": "boolean", "description": "Write every parameter, not only those that differ from the usual." } }), &["method"]) },
        { "name": "recipe_to_draft", "description": "Build a draft from a recipe (see method_as_recipe). Replaces a draft of the same name. Errors name the recipe line.",
          "inputSchema": schema(json!({ "name": s("Draft name."), "recipe": s("The recipe text."),
            "layout_from": s("Draft name or saved path whose worktable layout and settings to use (default: the draft being replaced, else none).") }), &["name", "recipe"]) },
        { "name": "save_method", "description": "Write a draft as a .met file in the workspace's Methods folder. Refuses to replace a file unless overwrite is true (then the old file is kept as .met.bak).",
          "inputSchema": schema(json!({ "method": s("Draft name."), "path": s("Path relative to Methods/ (default: <name>.met)."), "overwrite": { "type": "boolean" } }), &["method"]) },
    ])
}

fn arg_str<'a>(args: &'a Json, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Json::as_str)
        .ok_or_else(|| format!("missing {key}"))
}

fn arg_usize(args: &Json, key: &str) -> Result<usize, String> {
    args.get(key)
        .and_then(Json::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| format!("missing or bad {key} (a step position from 0)"))
}

fn str_map(args: &Json, key: &str) -> Result<Vec<(String, String)>, String> {
    let Some(obj) = args.get(key) else {
        return Ok(Vec::new());
    };
    let obj = obj
        .as_object()
        .ok_or_else(|| format!("{key} must be an object"))?;
    obj.iter()
        .map(|(k, v)| {
            let text = match v {
                Json::String(s) => s.clone(),
                Json::Number(n) => n.to_string(),
                Json::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
                other => return Err(format!("{key}.{k} must be text, not {other}")),
            };
            Ok((k.clone(), text))
        })
        .collect()
}

fn paths(args: &Json, key: &str) -> Vec<PathBuf> {
    args.get(key)
        .and_then(Json::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Json::as_str)
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

/// Folders below `dir` holding a Workspace.config (a few levels down).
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

fn value_text(v: &Option<Value>) -> String {
    v.as_ref()
        .map(Value::raw)
        .unwrap_or_else(|| "(null)".into())
}

fn is_well_key(key: &str) -> bool {
    key.split_once('.').is_some_and(|(w, _)| {
        let b = w.as_bytes();
        b.len() == 3 && b[0].is_ascii_uppercase() && b[1].is_ascii_digit() && b[2].is_ascii_digit()
    })
}

fn describe_step(i: usize, s: &Step, ws: &Workspace, out: &mut String) {
    let device = ws
        .device(&s.device_id)
        .map(|d| d.name.as_str())
        .unwrap_or("?");
    let off = if s.enabled { "" } else { " (disabled)" };
    let _ = write!(out, "[{i}] {device}: {}{off}", s.command_name);
    let mut wells = 0;
    let mut shown = Vec::new();
    for p in &s.parameters {
        if p.key == "VID" {
            continue;
        }
        if is_well_key(&p.key) {
            wells += 1;
            continue;
        }
        let v = value_text(&p.value);
        if !v.is_empty() && v != "(null)" {
            shown.push(format!("{}={}", p.key, v));
        }
    }
    if !shown.is_empty() {
        let _ = write!(out, "  {}", shown.join(", "));
    }
    if wells > 0 {
        let _ = write!(out, "  (+{wells} per-well values)");
    }
    out.push('\n');
}

impl Session {
    fn open(&self) -> Result<&Open, String> {
        self.open
            .as_ref()
            .ok_or_else(|| "no workspace open; call open_workspace first".into())
    }

    /// Run one tool; drafts it changed are published to `draft_dir`.
    pub fn call(&mut self, name: &str, args: &Json) -> ToolResult {
        let result = self.run_tool(name, args);
        if result.is_ok() {
            let changed = match name {
                "new_method" | "open_method" => args
                    .get("name")
                    .or_else(|| args.get("path"))
                    .and_then(Json::as_str),
                "recipe_to_draft" => args.get("name").and_then(Json::as_str),
                "add_step" | "set_params" | "remove_step" | "set_enabled" | "save_method" => {
                    args.get("method").and_then(Json::as_str)
                }
                _ => None,
            };
            if let Some(n) = changed {
                self.publish(n);
            }
        }
        result
    }

    /// Write a draft to `draft_dir` (best effort: the tool already succeeded).
    fn publish(&self, name: &str) {
        let Some(dir) = &self.draft_dir else { return };
        let key = if self.drafts.contains_key(name) {
            name.to_owned()
        } else {
            name.trim_end_matches(".met").to_owned()
        };
        let Some(d) = self.drafts.get(&key) else {
            return;
        };
        let _ = std::fs::create_dir_all(dir);
        let tmp = dir.join(format!(".{}.tmp", file_name(&key)));
        if std::fs::write(&tmp, d.method.to_bytes()).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join(format!("{}.met", file_name(&key))));
        }
    }

    fn run_tool(&mut self, name: &str, args: &Json) -> ToolResult {
        match name {
            "open_workspace" => self.open_workspace(args),
            "list_methods" => self.list_methods(),
            "read_method" => self.read_method(args),
            "list_commands" => self.list_commands(args),
            "describe_command" => self.describe_command(args),
            "new_method" => self.new_method(args),
            "open_method" => self.open_method(args),
            "add_step" => self.add_step(args),
            "set_params" => self.set_params(args),
            "remove_step" => self.remove_step(args),
            "set_enabled" => self.set_enabled(args),
            "check_method" => self.check_method(args),
            "simulate_method" => self.simulate_method(args),
            "save_method" => self.save_method(args),
            "method_as_recipe" => self.method_as_recipe(args),
            "recipe_to_draft" => self.recipe_to_draft(args),
            other => Err(format!("unknown tool {other}")),
        }
    }

    fn open_workspace(&mut self, args: &Json) -> ToolResult {
        let path = PathBuf::from(arg_str(args, "path")?);
        let ws = Workspace::read(&path).map_err(|e| e.to_string())?;
        let (inst, problems) = Instrument::read_auto(&ws, &paths(args, "program_data"));
        let mut learned = vec![Workspace::read(&path).map_err(|e| e.to_string())?];
        for dir in paths(args, "learn_from") {
            let mut found = Vec::new();
            find_workspaces(&dir, 0, &mut found);
            learned.extend(found.iter().filter_map(|f| Workspace::read(f).ok()));
        }
        let catalog = CommandCatalog::from_workspaces(&learned);
        let templates = Templates::learn(&learned);
        let mut out = format!(
            "Workspace {} ({})\nDevices:\n",
            ws.name,
            ws.folder.display()
        );
        for d in &ws.devices {
            let tools =
                inst.components
                    .get(&d.name)
                    .map(|c| {
                        c.iter()
                            .filter(|c| c.kind != "Axis" && c.kind != "GantryRobotArm")
                            .map(|c| {
                                let off = c.settings.iter().any(|(k, v)| {
                                    k == "Enabled" && v.eq_ignore_ascii_case("false")
                                });
                                format!("{}{}", c.name, if off { " (disabled)" } else { "" })
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
            let n = templates.for_class(&d.class_name).count();
            let _ = writeln!(
                out,
                "  {} ({}): {n} known commands{}",
                d.name,
                d.class_name,
                if tools.is_empty() {
                    String::new()
                } else {
                    format!("; tools: {tools}")
                }
            );
        }
        for w in &ws.worktables {
            let names: Vec<&str> = w.locations.iter().map(|l| l.name.as_str()).collect();
            let _ = writeln!(out, "Worktable {}: {}", w.name, names.join(", "));
        }
        for (kind, names) in &inst.lists {
            let _ = writeln!(
                out,
                "{kind}: {}",
                if names.is_empty() {
                    "(empty)".into()
                } else {
                    names.join(", ")
                }
            );
        }
        let _ = writeln!(
            out,
            "{} methods; command shapes learned from {} workspaces.",
            ws.methods.iter().filter(|m| !m.archived).count(),
            learned.len()
        );
        for p in problems {
            let _ = writeln!(out, "could not read {p}");
        }
        self.open = Some(Open {
            ws,
            inst,
            catalog,
            templates,
        });
        self.drafts.clear();
        Ok(out)
    }

    fn list_methods(&self) -> ToolResult {
        let o = self.open()?;
        let mut out = String::new();
        for mf in o.ws.methods.iter().filter(|m| !m.archived) {
            match &mf.method {
                Ok(m) => {
                    let _ = writeln!(
                        out,
                        "{}  ({} steps){}",
                        mf.path.display(),
                        m.steps.len(),
                        if m.description.is_empty() {
                            String::new()
                        } else {
                            format!("  {}", m.description)
                        }
                    );
                }
                Err(e) => {
                    let _ = writeln!(out, "{}  (unreadable: {e})", mf.path.display());
                }
            }
        }
        if !self.drafts.is_empty() {
            let _ = writeln!(
                out,
                "Drafts: {}",
                self.drafts.keys().cloned().collect::<Vec<_>>().join(", ")
            );
        }
        Ok(out)
    }

    /// A draft by name, or a saved method by path (read-only copy).
    fn method(&self, key: &str) -> Result<Method, String> {
        if let Some(d) = self.drafts.get(key) {
            return Ok(d.method.clone());
        }
        let o = self.open()?;
        let wanted = key.replace('\\', "/").to_lowercase();
        let mf =
            o.ws.methods
                .iter()
                .find(|m| m.path.to_string_lossy().replace('\\', "/").to_lowercase() == wanted)
                .ok_or_else(|| format!("no draft or method {key:?}"))?;
        mf.method.clone().map_err(|e| format!("{key}: {e}"))
    }

    fn read_method(&self, args: &Json) -> ToolResult {
        let o = self.open()?;
        let m = self.method(arg_str(args, "method")?)?;
        let mut out = String::new();
        if !m.description.is_empty() {
            let _ = writeln!(out, "{}", m.description);
        }
        let _ = writeln!(out, "{} steps:", m.steps.len());
        for (i, s) in m.steps.iter().enumerate() {
            describe_step(i, s, &o.ws, &mut out);
        }
        Ok(out)
    }

    fn list_commands(&self, args: &Json) -> ToolResult {
        let o = self.open()?;
        let only = args.get("device").and_then(Json::as_str);
        let mut out = String::new();
        for d in
            o.ws.devices
                .iter()
                .filter(|d| only.is_none_or(|n| n == d.name))
        {
            let mut cmds: Vec<_> = o.templates.for_class(&d.class_name).collect();
            cmds.sort_by_key(|t| std::cmp::Reverse(t.uses));
            let _ = writeln!(out, "{} ({}):", d.name, d.class_name);
            for t in cmds {
                let _ = writeln!(out, "  {}  (used {}×)", t.command_name, t.uses);
            }
        }
        if out.is_empty() {
            return Err(format!("no device {:?}", only.unwrap_or_default()));
        }
        Ok(out)
    }

    fn template(
        &self,
        device: &str,
        command: &str,
    ) -> Result<(&mm4_format::templates::CommandTemplate, String), String> {
        let o = self.open()?;
        let d =
            o.ws.devices
                .iter()
                .find(|d| d.name == device)
                .ok_or_else(|| {
                    format!(
                        "no device {device:?}; devices: {}",
                        o.ws.devices
                            .iter()
                            .map(|d| d.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })?;
        let t = o.templates.get(&d.class_name, command).ok_or_else(|| {
            format!("{device} has no known command {command:?} (no method we have uses it); see list_commands")
        })?;
        Ok((t, d.id.clone()))
    }

    fn describe_command(&self, args: &Json) -> ToolResult {
        let (t, _) = self.template(arg_str(args, "device")?, arg_str(args, "command")?)?;
        let mut out = format!(
            "{} on {} (id {}), used {}× in our methods. Parameters:\n",
            t.command_name, t.class_name, t.command_id, t.uses
        );
        for p in &t.params {
            let ty = p
                .type_name
                .as_deref()
                .map(|t| {
                    t.split(',')
                        .next()
                        .unwrap_or(t)
                        .trim_start_matches("System.")
                })
                .unwrap_or("null");
            let _ = write!(out, "  {} ({ty})", p.key);
            if let Some(d) = &p.default {
                let _ = write!(out, " usual {d:?}");
            }
            if !p.examples.is_empty() {
                let _ = write!(
                    out,
                    "; also {}",
                    p.examples
                        .iter()
                        .map(|e| format!("{e:?}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            out.push('\n');
        }
        if !t.per_well.is_empty() {
            let _ = writeln!(out, "Per well (A01…H12): {}", t.per_well.join(", "));
        }
        Ok(out)
    }

    fn new_method(&mut self, args: &Json) -> ToolResult {
        self.open()?;
        let name = arg_str(args, "name")?.to_owned();
        if self.drafts.contains_key(&name) {
            return Err(format!("a draft {name:?} is already open"));
        }
        let mut method = mm4_format::recipe::empty_method();
        method.description = args
            .get("description")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_owned();
        self.drafts
            .insert(name.clone(), Draft { method, path: None });
        Ok(format!("New draft {name:?}. Add steps with add_step."))
    }

    fn open_method(&mut self, args: &Json) -> ToolResult {
        let path = arg_str(args, "path")?;
        let method = self.method(path)?;
        let name = args
            .get("name")
            .and_then(Json::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| path.trim_end_matches(".met").to_owned());
        let n = method.steps.len();
        self.drafts.insert(
            name.clone(),
            Draft {
                method,
                path: Some(PathBuf::from(path)),
            },
        );
        Ok(format!("Opened {path} as draft {name:?} ({n} steps)."))
    }

    fn draft(&mut self, args: &Json) -> Result<&mut Draft, String> {
        let name = arg_str(args, "method")?;
        self.drafts
            .get_mut(name)
            .ok_or_else(|| format!("no draft {name:?}; use new_method or open_method"))
    }

    fn add_step(&mut self, args: &Json) -> ToolResult {
        let (step, label) = {
            let device = arg_str(args, "device")?;
            let command = arg_str(args, "command")?;
            let (t, device_id) = self.template(device, command)?;
            let step = t.build(&device_id, &str_map(args, "params")?)?;
            (step, format!("{device}: {command}"))
        };
        let at = args
            .get("at")
            .and_then(Json::as_u64)
            .and_then(|n| usize::try_from(n).ok());
        let d = self.draft(args)?;
        if d.method.steps.len() >= MAX_STEPS {
            return Err(format!("a method here is limited to {MAX_STEPS} steps"));
        }
        let pos = at.unwrap_or(d.method.steps.len()).min(d.method.steps.len());
        d.method.steps.insert(pos, step);
        Ok(format!(
            "Added [{pos}] {label}. The method has {} steps.",
            d.method.steps.len()
        ))
    }

    fn set_params(&mut self, args: &Json) -> ToolResult {
        let i = arg_usize(args, "step")?;
        let values = str_map(args, "params")?;
        let d = self.draft(args)?;
        let step = d
            .method
            .steps
            .get_mut(i)
            .ok_or_else(|| format!("no step {i}"))?;
        for (k, raw) in &values {
            let p = step
                .parameters
                .iter_mut()
                .find(|p| &p.key == k)
                .ok_or_else(|| {
                    format!("step {i} ({}) has no parameter {k:?}", step.command_name)
                })?;
            let ty = p.value.as_ref().map(|v| v.type_name().to_owned());
            let v = Value::parse(ty.as_deref(), raw);
            if let Value::Unparsed { type_name, .. } = &v {
                return Err(format!("{raw:?} is not a valid {type_name} for {k}"));
            }
            p.value = Some(v);
        }
        Ok(format!(
            "Step {i}: set {}.",
            values
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(", ")
        ))
    }

    fn remove_step(&mut self, args: &Json) -> ToolResult {
        let i = arg_usize(args, "step")?;
        let d = self.draft(args)?;
        if i >= d.method.steps.len() {
            return Err(format!("no step {i}"));
        }
        let s = d.method.steps.remove(i);
        Ok(format!(
            "Removed [{i}] {}. {} steps left; later steps moved up one.",
            s.command_name,
            d.method.steps.len()
        ))
    }

    fn set_enabled(&mut self, args: &Json) -> ToolResult {
        let i = arg_usize(args, "step")?;
        let on = args
            .get("enabled")
            .and_then(Json::as_bool)
            .ok_or("missing enabled")?;
        let d = self.draft(args)?;
        let s = d
            .method
            .steps
            .get_mut(i)
            .ok_or_else(|| format!("no step {i}"))?;
        s.enabled = on;
        Ok(format!(
            "Step {i} ({}) {}.",
            s.command_name,
            if on { "enabled" } else { "disabled" }
        ))
    }

    fn check_method(&self, args: &Json) -> ToolResult {
        let o = self.open()?;
        let m = self.method(arg_str(args, "method")?)?;
        let mut found = compat::check(&m, &o.ws, &o.inst, &o.catalog);
        found.extend(compat::unusual_parameters(&m, &o.ws, &o.templates));
        let errors = found.iter().filter(|f| f.level == Level::Error).count();
        let mut out = if errors == 0 {
            "MM4 should open this method in this workspace.\n".to_owned()
        } else {
            format!("{errors} problem(s) would stop MM4 opening or running it:\n")
        };
        for f in &found {
            let level = match f.level {
                Level::Error => "error",
                Level::Warning => "warning",
                Level::Note => "note",
            };
            let at = f
                .step
                .map(|s| format!("step {s}"))
                .unwrap_or_else(|| "layout".into());
            let _ = writeln!(out, "- {level} ({at}) {}: {}", f.what, f.message);
        }
        Ok(out)
    }

    fn simulate_method(&self, args: &Json) -> ToolResult {
        let o = self.open()?;
        let m = self.method(arg_str(args, "method")?)?;
        let mut host = ScriptedHost {
            default_answer: args
                .get("default_answer")
                .and_then(Json::as_str)
                .map(str::to_owned),
            ..ScriptedHost::default()
        };
        for (k, v) in str_map(args, "answers")? {
            host.answer(&k, &v);
        }
        let mut vars = Variables::default();
        for (k, v) in str_map(args, "set")? {
            vars.set(&k, v).map_err(|e| e.to_string())?;
        }
        let start = mm4_runner::time::parse_timestamp("01/05/2026 09:00:00").unwrap_or(0.0);
        let mut clock = SimClock::starting_at(start);
        let mut sim = SimDevices::default();
        let report = {
            let mut devices = theta_odm::ThetaDevices::simulated(&o.ws, start, &mut sim)
                .map_err(|e| e.to_string())?;
            let mut runner = Runner::new(&o.ws, &mut devices, &mut host);
            runner.step_limit = 200_000;
            runner.run("draft", &m, vars, &mut clock)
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
            let _ = writeln!(out, "{:>8.1}s {line}", e.at);
            if out.len() > 60_000 {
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
        let _ = writeln!(out, "{end} after {} steps.", report.steps_executed);
        Ok(out)
    }

    fn method_as_recipe(&self, args: &Json) -> ToolResult {
        let o = self.open()?;
        let m = self.method(arg_str(args, "method")?)?;
        let full = args.get("full").and_then(Json::as_bool).unwrap_or(false);
        let mut text = mm4_format::recipe::export(&m, &o.ws, &o.templates, full, None)?;
        if mm4_format::recipe::needs_base(&m).is_some() {
            text.push_str(
                "\n# (This method has a worktable layout; recipe_to_draft keeps it when\n# layout_from names this method or the draft is replaced.)\n",
            );
        }
        Ok(text)
    }

    fn recipe_to_draft(&mut self, args: &Json) -> ToolResult {
        let name = arg_str(args, "name")?.to_owned();
        let text = arg_str(args, "recipe")?;
        let r = mm4_format::recipe::parse(text)?;
        if r.steps.len() > MAX_STEPS {
            return Err(format!("at most {MAX_STEPS} steps"));
        }
        let base = match args.get("layout_from").and_then(Json::as_str) {
            Some(from) => Some(self.method(from)?),
            None => self.drafts.get(&name).map(|d| d.method.clone()),
        };
        let o = self.open()?;
        let (m, notes) = mm4_format::recipe::assemble(&r, &o.ws, &o.templates, base)?;
        let n = m.steps.len();
        let path = self.drafts.get(&name).and_then(|d| d.path.clone());
        self.drafts.insert(name.clone(), Draft { method: m, path });
        let mut out = format!("Draft {name:?} built from the recipe: {n} steps.");
        for note in notes {
            out.push_str(&format!("\nnote: {note}"));
        }
        Ok(out)
    }

    fn save_method(&mut self, args: &Json) -> ToolResult {
        let folder = self.open()?.ws.folder.join("Methods");
        let overwrite = args
            .get("overwrite")
            .and_then(Json::as_bool)
            .unwrap_or(false);
        let name = arg_str(args, "method")?.to_owned();
        let d = self.draft(args)?;
        let rel = match args.get("path").and_then(Json::as_str) {
            Some(p) => PathBuf::from(p),
            None => d
                .path
                .clone()
                .unwrap_or_else(|| PathBuf::from(format!("{name}.met"))),
        };
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err("path must be inside the workspace's Methods folder".into());
        }
        if rel.extension().is_none_or(|e| e != "met") {
            return Err("path must end in .met".into());
        }
        let target = folder.join(&rel);
        if target.exists() {
            if !overwrite {
                return Err(format!("{} exists; pass overwrite: true to replace it (the old one is kept as .met.bak)", rel.display()));
            }
            let bak = target.with_extension("met.bak");
            std::fs::copy(&target, &bak).map_err(|e| format!("backing up: {e}"))?;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let bytes = d.method.to_bytes();
        // What we write must read back the same.
        let check = Method::parse(&mm4_format::text::decode(&bytes).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        if check != d.method {
            return Err(
                "internal: the written method doesn't read back the same; not saved".into(),
            );
        }
        std::fs::write(&target, bytes).map_err(|e| e.to_string())?;
        d.path = Some(rel.clone());
        Ok(format!(
            "Saved {} ({} steps).",
            target.display(),
            d.method.steps.len()
        ))
    }
}

#[cfg(test)]
mod recipe_tests {
    use super::*;

    /// A method read as a recipe and built back as a draft is the same
    /// method; an edited recipe changes the draft.
    #[test]
    fn recipe_tools_round_trip() -> Result<(), String> {
        let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../test-workspaces/LO491 gj 96SV");
        if !ws.is_dir() {
            return Ok(());
        }
        let mut s = Session::default();
        s.call(
            "open_workspace",
            &json!({ "path": ws.display().to_string() }),
        )?;
        s.call(
            "open_method",
            &json!({ "path": "IMCStips_1mL gj fixed.met", "name": "imcs" }),
        )?;
        let original = s.method("imcs")?;
        let text = s.call("method_as_recipe", &json!({ "method": "imcs" }))?;
        assert!(text.starts_with("# Green Jeans recipe 1"));
        s.call(
            "recipe_to_draft",
            &json!({ "name": "imcs", "recipe": text }),
        )?;
        let norm = |m: &Method| {
            let mut steps = m.steps.clone();
            for st in &mut steps {
                st.device_id.make_ascii_lowercase();
                st.parameters.sort_by(|a, b| a.key.cmp(&b.key));
            }
            steps
        };
        assert_eq!(norm(&s.method("imcs")?), norm(&original));
        assert_eq!(
            s.method("imcs")?.worktable_resource_maps,
            original.worktable_resource_maps
        );
        let edited = text.replacen("\n1. ", "\n(off) Wait @Logic\n    Duration = 2\n\n1. ", 1);
        s.call(
            "recipe_to_draft",
            &json!({ "name": "imcs", "recipe": edited }),
        )?;
        let m = s.method("imcs")?;
        assert_eq!(m.steps.len(), original.steps.len() + 1);
        assert!(!m.steps[1].enabled);
        let bad = s.call(
            "recipe_to_draft",
            &json!({ "name": "x", "recipe": "Wait @Nowhere\n" }),
        );
        assert!(bad.is_err_and(|e| e.contains("line 1")));
        Ok(())
    }
}
