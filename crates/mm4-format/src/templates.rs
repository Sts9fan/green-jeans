//! What each command looks like, learned from methods MM4 wrote: its
//! command id, every parameter in MM4's order with its type, and real
//! example values. Building a step from a template gives MM4 exactly the
//! shape it expects.

use crate::method::{Parameter, Step};
use crate::value::Value;
use crate::workspace::Workspace;
use serde::Serialize;
use std::collections::BTreeMap;

/// One parameter of a command.
#[derive(Debug, Clone, Serialize)]
pub struct ParamTemplate {
    pub key: String,
    /// .NET type MM4 writes, e.g. `System.Double, mscorlib`; `None` for `<Null/>`.
    pub type_name: Option<String>,
    /// The most common value in our methods (the default for new steps).
    pub default: Option<String>,
    /// Up to five other values seen.
    pub examples: Vec<String>,
    /// How many steps of this command have the parameter.
    pub seen: usize,
}

/// A command as our methods use it.
#[derive(Debug, Clone, Serialize)]
pub struct CommandTemplate {
    /// As MM4 shows it, e.g. `Aspirate(VVP96)` or `If`.
    pub command_name: String,
    /// Device class: `Core`, `Liquid Handler Device`, `theta ODM`, …
    pub class_name: String,
    pub command_id: String,
    /// Whether steps repeat the id as a `VID` parameter.
    pub has_vid: bool,
    pub has_estimate_time: bool,
    /// How many steps in our methods use it.
    pub uses: usize,
    /// In MM4's order (the order of the most complete example).
    pub params: Vec<ParamTemplate>,
    /// Parameters repeated per well (A01.volume …): the pattern, e.g. `<well>.volume`.
    pub per_well: Vec<String>,
    /// The most complete real step, used as the pattern for new ones.
    #[serde(skip)]
    pub example: Option<Step>,
}

/// Every command template, by (device class, command name).
#[derive(Debug, Clone, Default)]
pub struct Templates {
    pub commands: BTreeMap<(String, String), CommandTemplate>,
}

fn is_well_key(key: &str) -> Option<&str> {
    let (well, rest) = key.split_once('.')?;
    let b = well.as_bytes();
    (b.len() == 3 && b[0].is_ascii_uppercase() && b[1].is_ascii_digit() && b[2].is_ascii_digit())
        .then_some(rest)
}

struct Acc {
    command_id: String,
    has_vid: bool,
    has_estimate_time: bool,
    uses: usize,
    order: Vec<String>,
    types: BTreeMap<String, Option<String>>,
    values: BTreeMap<String, BTreeMap<String, usize>>,
    seen: BTreeMap<String, usize>,
    per_well: Vec<String>,
    example: Option<Step>,
}

impl Templates {
    /// Learn from every readable, current method in these workspaces.
    /// Learn from the workspaces beside `folder` (its parent's workspaces),
    /// or from `folder` alone when it has none: what the app, `gj` and the
    /// MCP server learn from by default. Returns how many workspaces.
    pub fn learn_near(folder: &std::path::Path) -> (Templates, usize) {
        let mut dirs = Vec::new();
        let full = folder
            .canonicalize()
            .unwrap_or_else(|_| folder.to_path_buf());
        if let Some(parent) = full.parent() {
            crate::workspace::find_workspaces(parent, 0, &mut dirs);
        }
        if dirs.is_empty() {
            dirs.push(folder.to_path_buf());
        }
        let wss: Vec<Workspace> = dirs
            .iter()
            .filter_map(|d| Workspace::read(d).ok())
            .collect();
        (Templates::learn(&wss), wss.len())
    }

    pub fn learn<'a>(workspaces: impl IntoIterator<Item = &'a Workspace>) -> Templates {
        let mut acc: BTreeMap<(String, String), Acc> = BTreeMap::new();
        for ws in workspaces {
            for mf in ws.methods.iter().filter(|m| !m.archived) {
                let Ok(m) = &mf.method else { continue };
                for s in &m.steps {
                    let Some(device) = ws.device(&s.device_id) else {
                        continue;
                    };
                    let key = (device.class_name.clone(), s.command_name.clone());
                    let a = acc.entry(key).or_insert_with(|| Acc {
                        command_id: s.command_id.to_lowercase(),
                        has_vid: false,
                        has_estimate_time: false,
                        uses: 0,
                        order: Vec::new(),
                        types: BTreeMap::new(),
                        values: BTreeMap::new(),
                        seen: BTreeMap::new(),
                        per_well: Vec::new(),
                        example: None,
                    });
                    if a.example
                        .as_ref()
                        .is_none_or(|e| s.parameters.len() > e.parameters.len())
                    {
                        a.example = Some(s.clone());
                    }
                    a.uses += 1;
                    a.has_estimate_time |= s.estimate_time.is_some();
                    let mut keys = Vec::new();
                    for p in &s.parameters {
                        if p.key == "VID" {
                            a.has_vid = true;
                            continue;
                        }
                        if let Some(rest) = is_well_key(&p.key) {
                            let pattern = format!("<well>.{rest}");
                            if !a.per_well.contains(&pattern) {
                                a.per_well.push(pattern);
                            }
                            continue;
                        }
                        keys.push(p.key.clone());
                        *a.seen.entry(p.key.clone()).or_default() += 1;
                        let ty = p.value.as_ref().map(|v| v.type_name().to_owned());
                        a.types.entry(p.key.clone()).or_insert(ty);
                        if let Some(v) = &p.value {
                            *a.values
                                .entry(p.key.clone())
                                .or_default()
                                .entry(v.raw())
                                .or_default() += 1;
                        }
                    }
                    // Keep the longest key order seen: MM4 writes them all, in one order.
                    if keys.len() > a.order.len() {
                        a.order = keys;
                    }
                }
            }
        }
        let commands = acc
            .into_iter()
            .map(|((class, name), a)| {
                let mut order = a.order.clone();
                for k in a.seen.keys() {
                    if !order.contains(k) {
                        order.push(k.clone());
                    }
                }
                let params = order
                    .iter()
                    .map(|k| {
                        let mut vals: Vec<(&String, &usize)> = a
                            .values
                            .get(k)
                            .map(|v| v.iter().collect())
                            .unwrap_or_default();
                        vals.sort_by(|x, y| y.1.cmp(x.1));
                        let default = vals.first().map(|(v, _)| (*v).clone());
                        let examples = vals
                            .iter()
                            .skip(1)
                            .take(5)
                            .map(|(v, _)| (*v).clone())
                            .collect();
                        ParamTemplate {
                            key: k.clone(),
                            type_name: a.types.get(k).cloned().flatten(),
                            default,
                            examples,
                            seen: a.seen.get(k).copied().unwrap_or(0),
                        }
                    })
                    .collect();
                (
                    (class.clone(), name.clone()),
                    CommandTemplate {
                        command_name: name,
                        class_name: class,
                        command_id: a.command_id,
                        has_vid: a.has_vid,
                        has_estimate_time: a.has_estimate_time,
                        uses: a.uses,
                        params,
                        per_well: a.per_well,
                        example: a.example,
                    },
                )
            })
            .collect();
        Templates { commands }
    }

    pub fn get(&self, class_name: &str, command_name: &str) -> Option<&CommandTemplate> {
        self.commands
            .get(&(class_name.to_owned(), command_name.to_owned()))
    }

    /// Templates for one device class.
    pub fn for_class<'a>(
        &'a self,
        class_name: &'a str,
    ) -> impl Iterator<Item = &'a CommandTemplate> {
        self.commands
            .values()
            .filter(move |t| t.class_name == class_name)
    }
}

impl CommandTemplate {
    /// A new step on `device_id`, shaped like the most complete real step:
    /// its full parameter list (per-well ones included), ordinary parameters
    /// at their usual values, then `values` (key -> text) applied with each
    /// parameter's own type. Unknown keys are an error, so a typo can't slip
    /// into a method.
    pub fn build(&self, device_id: &str, values: &[(String, String)]) -> Result<Step, String> {
        let example = self
            .example
            .as_ref()
            .ok_or_else(|| format!("no example step for {}", self.command_name))?;
        for (k, _) in values {
            if k == "VID" || !example.parameters.iter().any(|p| &p.key == k) {
                let keys: Vec<&str> = self.params.iter().map(|p| p.key.as_str()).collect();
                let wells = if self.per_well.is_empty() {
                    String::new()
                } else {
                    format!(" (and per well: {})", self.per_well.join(", "))
                };
                return Err(format!(
                    "{} has no parameter {k:?}; it has: {}{wells}",
                    self.command_name,
                    keys.join(", ")
                ));
            }
        }
        let mut parameters = Vec::with_capacity(example.parameters.len());
        for p in &example.parameters {
            let ty = p.value.as_ref().map(|v| v.type_name().to_owned());
            let given = values
                .iter()
                .find(|(k, _)| k == &p.key)
                .map(|(_, v)| v.clone());
            let value = if p.key == "VID" {
                Some(Value::Guid(self.command_id.clone()))
            } else if let Some(raw) = given {
                match &ty {
                    None => Some(Value::Text(raw)),
                    Some(ty) => {
                        let v = Value::parse(Some(ty), &raw);
                        if let Value::Unparsed { .. } = v {
                            return Err(format!(
                                "{}: {raw:?} is not a valid {ty} for {}",
                                self.command_name, p.key
                            ));
                        }
                        Some(v)
                    }
                }
            } else if is_well_key(&p.key).is_some() {
                p.value.clone()
            } else {
                // The usual value for this parameter, in its type.
                let usual = self
                    .params
                    .iter()
                    .find(|t| t.key == p.key)
                    .and_then(|t| t.default.clone());
                match (&ty, usual) {
                    (Some(ty), Some(raw)) => Some(Value::parse(Some(ty), &raw)),
                    _ => p.value.clone(),
                }
            };
            parameters.push(Parameter {
                key: p.key.clone(),
                value,
            });
        }
        Ok(Step {
            device_id: device_id.to_owned(),
            command_id: self.command_id.clone(),
            command_name: self.command_name.clone(),
            enabled: true,
            estimate_time: (self.has_estimate_time || example.estimate_time.is_some())
                .then_some(0.0),
            parameters,
            other: example.other.clone(),
        })
    }
}

impl Templates {
    /// The step redone for another head of the same device:
    /// `Aspirate(96ST)` → `Aspirate(96SV)`, built from that command as real
    /// methods have it (its id and parameters), keeping the step's values
    /// wherever the new command has the parameter with the same type.
    /// Returns the new step and what didn't carry over.
    pub fn retarget(
        &self,
        class_name: &str,
        step: &Step,
        tool: &str,
    ) -> Result<(Step, Vec<String>), String> {
        let new_name = format!("{}({tool})", step.command());
        let t = self.get(class_name, &new_name).ok_or_else(|| {
            format!("no {new_name} step in the methods learned from, so its id isn't known")
        })?;
        let mut s = t.build(&step.device_id, &[])?;
        s.enabled = step.enabled;
        s.estimate_time = step.estimate_time.or(s.estimate_time);
        let mut notes = Vec::new();
        // Per-well values: the step's own wells, for the patterns the new command has.
        let patterns: Vec<String> = s
            .parameters
            .iter()
            .filter_map(|p| is_well_key(&p.key).map(str::to_owned))
            .collect();
        let had_wells = !patterns.is_empty();
        s.parameters.retain(|p| is_well_key(&p.key).is_none());
        for p in &step.parameters {
            if p.key == "VID" {
                continue;
            }
            if let Some(rest) = is_well_key(&p.key) {
                if had_wells && patterns.iter().any(|x| x == rest) {
                    s.parameters.push(p.clone());
                } else if !notes
                    .iter()
                    .any(|n: &String| n.ends_with(&format!(" .{rest}")))
                {
                    notes.push(format!("per-well values dropped: .{rest}"));
                }
                continue;
            }
            let short = p
                .key
                .strip_suffix("String")
                .filter(|k| s.parameters.iter().any(|q| q.key == *k))
                .map(str::to_owned);
            match s.parameters.iter_mut().find(|q| q.key == p.key) {
                Some(q) => {
                    let same_type = match (&q.value, &p.value) {
                        (Some(a), Some(b)) => a.type_name() == b.type_name(),
                        _ => true,
                    };
                    if same_type {
                        q.value.clone_from(&p.value);
                    } else {
                        notes.push(format!(
                            "{} has another type on {tool}; left at its usual value",
                            p.key
                        ));
                    }
                }
                // `tipLoadForceString` on one head is `tipLoadForce` on another.
                None if short.is_some() => {
                    let k = short.unwrap_or_default();
                    let raw = p.value.as_ref().map(Value::raw).unwrap_or_default();
                    if let Some(q) = s.parameters.iter_mut().find(|q| q.key == k) {
                        let ty = q.value.as_ref().map(|v| v.type_name().to_owned());
                        match Value::parse(ty.as_deref(), &raw) {
                            Value::Unparsed { .. } => notes.push(format!(
                                "{} = {raw} couldn't become {k}; left at its usual value",
                                p.key
                            )),
                            v => q.value = Some(v),
                        }
                    }
                }
                // Same command, another head: keep what the step says (dropping
                // e.g. columnOffsetVariable would change what it does), but say so.
                None => {
                    notes.push(format!(
                        "{} = {} kept, but no {new_name} step in our methods has it: check in MM4",
                        p.key,
                        p.value.as_ref().map(Value::raw).unwrap_or_default()
                    ));
                    s.parameters.push(p.clone());
                }
            }
        }
        for q in &mut s.parameters {
            let carried = step
                .parameters
                .iter()
                .any(|p| p.key == format!("{}String", q.key));
            if q.key == "VID" || carried || step.parameters.iter().any(|p| p.key == q.key) {
                continue;
            }
            // A variable setting the step didn't have stays off: its "usual"
            // value would make the step follow a variable it never used.
            if q.key.ends_with("Variable") {
                if q.value
                    .as_ref()
                    .and_then(Value::as_text)
                    .is_some_and(|v| !v.is_empty())
                {
                    q.value = Some(Value::Text(String::new()));
                }
                notes.push(format!(
                    "{} is new on {tool}; left empty (no variable)",
                    q.key
                ));
            } else {
                notes.push(format!("{} is new on {tool}; at its usual value", q.key));
            }
        }
        Ok((s, notes))
    }
}

/// Every step of `device` that uses head `from` redone for head `to`
/// (`Templates::retarget`). Steps whose command has no `to` version in the
/// methods learned from are left as they are and reported.
pub fn use_tool(
    method: &crate::Method,
    ws: &Workspace,
    templates: &Templates,
    device: &str,
    from: &str,
    to: &str,
) -> (crate::Method, Vec<String>) {
    let mut m = method.clone();
    let mut notes = Vec::new();
    let Some(dev) = ws.devices.iter().find(|d| d.name == device) else {
        return (m, vec![format!("no device {device}")]);
    };
    let mut changed = 0;
    for (i, s) in m.steps.iter_mut().enumerate() {
        if !s.device_id.eq_ignore_ascii_case(&dev.id) || s.device_label() != Some(from) {
            continue;
        }
        match templates.retarget(&dev.class_name, s, to) {
            Ok((new, n)) => {
                for x in n {
                    notes.push(format!("step {i} {}: {x}", new.command_name));
                }
                *s = new;
                changed += 1;
            }
            Err(e) => notes.push(format!("step {i} {} NOT converted: {e}", s.command_name)),
        }
    }
    notes.insert(0, format!("{changed} step(s) moved from {from} to {to}"));
    (m, notes)
}

#[cfg(test)]
mod retarget_tests {
    use super::*;

    /// IMCStips step 13 (96ST) has columnOffsetVariable but no
    /// heightVariable; on 96SV it keeps the first and doesn't gain the second.
    #[test]
    fn a_variable_the_step_lacked_stays_empty() -> Result<(), String> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let (Ok(lo491), Ok(lo111)) = (
            Workspace::read(&root.join("target/MethodManager4/Workspaces/LO491")),
            Workspace::read(&root.join("target/LO111 MagTool")),
        ) else {
            return Ok(());
        };
        let t = Templates::learn([&lo491, &lo111]);
        let m = lo491
            .methods
            .iter()
            .find(|m| m.path.to_string_lossy() == "IMCStips_1mL.met")
            .and_then(|m| m.method.as_ref().ok())
            .ok_or("no IMCStips")?;
        let step = &m.steps[13];
        assert_eq!(step.command_name, "Aspirate(96ST)");
        assert!(step.parameter("heightVariable").is_none());
        let dev = lo491.device(&step.device_id).ok_or("no device")?;
        let (new, _) = t.retarget(&dev.class_name, step, "96SV")?;
        assert_eq!(new.command_name, "Aspirate(96SV)");
        let text = |k: &str| new.parameter(k).and_then(Value::as_text).map(str::to_owned);
        assert_eq!(text("columnOffsetVariable").as_deref(), Some("Col_Equil"));
        assert!(
            text("heightVariable").is_none_or(|v| v.is_empty()),
            "{:?}",
            text("heightVariable")
        );
        assert_eq!(
            new.parameter("height").map(Value::raw).as_deref(),
            Some("70")
        );
        Ok(())
    }
}
