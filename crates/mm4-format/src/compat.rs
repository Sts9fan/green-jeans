//! Does a method fit a workspace? Every device, tool, axis, location,
//! profile and labware a method names is checked against what the workspace
//! defines, and mismatches can be fixed in a copy of the method.

use crate::catalog::CommandCatalog;
use crate::instrument::Instrument;
use crate::method::{Method, Step};
use crate::object::{Node, Property};
use crate::value::Value;
use crate::workspace::Workspace;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// MM4 will refuse the method or the step will fail.
    Error,
    /// Probably wrong; MM4 may still open it.
    Warning,
    /// Not checked, or for information.
    Note,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub level: Level,
    /// The step position (from 0, as MM4 counts), or `None` for the method's
    /// worktable layout.
    pub step: Option<usize>,
    /// What kind of reference: device, tool, location, motion profile, …
    pub what: &'static str,
    /// The name or id the method uses.
    pub name: String,
    pub message: String,
    /// Names the workspace does have, to choose from.
    pub available: Vec<String>,
    /// How to fix it in the method, when that's possible.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<Fix>,
}

/// A fix a program can offer for a finding.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "fix", rename_all = "snake_case")]
pub enum Fix {
    /// Point steps on a missing device at this workspace's device of the same kind.
    UseDevice {
        from: String,
        to: String,
        to_name: String,
    },
    /// Point the labware at this workspace's definition of the same name.
    Relink { name: String },
    /// Choose another labware type from `available` (by type name).
    SwapLabware { name: String },
    /// Choose another name from `available`; replaced everywhere it's used.
    Rename { value: String },
    /// Enable a step (e.g. the disabled End If that makes MM4 stop).
    EnableStep { step: usize },
    /// The device config lacks this tool: make a workspace copy with it,
    /// brought from another config (`edit::add_tool`). Not a method change.
    AddTool { device: String, tool: String },
    /// The tool is in the device config but disabled: make a workspace copy
    /// with it enabled (`edit::enable_tool`). Not a method change.
    EnableTool { device: String, tool: String },
}

impl Fix {
    /// Fixes that change the workspace (a copy of it), not the method.
    pub fn is_workspace_change(&self) -> bool {
        matches!(self, Fix::AddTool { .. } | Fix::EnableTool { .. })
    }
}

/// Parameters that name something from a workspace list, and which list.
const LIST_PARAMETERS: [(&str, &str, &str); 9] = [
    ("motionProfileName", "motion profile", "MotionProfile"),
    ("_motionProfileName", "motion profile", "MotionProfile"),
    (
        "preAspirateLLDMotionProfile",
        "motion profile",
        "MotionProfile",
    ),
    ("flowrateOrPressure", "VVP pressure", "VVPPressure"),
    ("flowrateOrPressure1", "VVP pressure", "VVPPressure"),
    ("preAspirateLLDVVPParam", "VVP pressure", "VVPPressure"),
    ("_speedProfileName", "gripper speed", "GripperSpeed"),
    ("_speedProfile", "gripper speed", "GripperSpeed"),
    ("tipTypeName", "tip type", "TipType"),
];

/// Values that mean "use the default" rather than naming an entry.
const DEFAULTS: [&str; 3] = ["Default", "None", ""];

/// Parameters naming a worktable location, with the flag that says the
/// value is a location (when there is one).
const LOCATION_PARAMETERS: [(&str, Option<&str>); 3] = [
    ("_source", Some("_sourceByLocation")),
    ("_destination", Some("_destinationByLocation")),
    ("plateStackLocation", None),
];

/// Tool kinds in a device config.
const TOOL_KINDS: [&str; 5] = [
    "PipetteTool",
    "Gripper",
    "BarcodeReader",
    "LightTower",
    "Tool",
];

struct Ctx<'a> {
    ws: &'a Workspace,
    inst: &'a Instrument,
    out: Vec<Finding>,
    /// Labware the layout holds but the workspace doesn't define:
    /// (label, type name, category, location).
    missing_labware: Vec<(String, String, String, String)>,
    /// Every label in the method's worktable layout ("gDNA", "EB tips", …).
    layout_labels: Vec<String>,
}

impl Ctx<'_> {
    fn push(
        &mut self,
        level: Level,
        step: Option<usize>,
        what: &'static str,
        name: &str,
        message: String,
        available: Vec<String>,
    ) {
        self.out.push(Finding {
            level,
            step,
            what,
            name: name.to_owned(),
            message,
            available,
            fix: None,
        });
    }

    /// Attach a fix to the finding just pushed.
    fn fix(&mut self, fix: Fix) {
        if let Some(f) = self.out.last_mut() {
            f.fix = Some(fix);
        }
    }
}

fn text_param(step: &Step, key: &str) -> Option<String> {
    match step.parameter(key)? {
        Value::Text(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// A value built from variables (`#plate#`) can't be checked.
fn is_dynamic(s: &str) -> bool {
    s.contains('#')
}

/// Device classes that could own this step, from its command id.
pub fn classes_for(catalog: &CommandCatalog, step: &Step) -> Vec<String> {
    catalog.classes_for_id(&step.command_id)
}

/// Check a method against a workspace.
pub fn check(
    method: &Method,
    ws: &Workspace,
    inst: &Instrument,
    catalog: &CommandCatalog,
) -> Vec<Finding> {
    let mut cx = Ctx {
        ws,
        inst,
        out: Vec::new(),
        missing_labware: Vec::new(),
        layout_labels: layout_labels(method),
    };
    let device_names: Vec<String> = ws
        .devices
        .iter()
        .map(|d| format!("{} ({})", d.name, d.class_name))
        .collect();

    for (i, step) in method.steps.iter().enumerate() {
        let device = ws.device(&step.device_id);
        let Some(device) = device else {
            let classes = classes_for(catalog, step);
            let wanted = if classes.is_empty() {
                "its device".to_owned()
            } else {
                format!("a device of class {}", classes.join(" or "))
            };
            let candidates: Vec<String> = ws
                .devices
                .iter()
                .filter(|d| classes.contains(&d.class_name))
                .map(|d| d.name.clone())
                .collect();
            let message = match candidates.as_slice() {
                [] => format!(
                    "{} needs {wanted}, which this workspace doesn't have (device id {} is not in Workspace.config)",
                    step.command_name, step.device_id
                ),
                [one] => format!(
                    "{} uses device id {}, which is not in Workspace.config; this workspace's {one} is the same kind (fixable)",
                    step.command_name, step.device_id
                ),
                many => format!(
                    "{} uses device id {}, which is not in Workspace.config; candidates: {}",
                    step.command_name,
                    step.device_id,
                    many.join(", ")
                ),
            };
            cx.push(
                Level::Error,
                Some(i),
                "device",
                &step.device_id,
                message,
                device_names.clone(),
            );
            if let [one] = candidates.as_slice() {
                if let Some(d) = ws.devices.iter().find(|d| &d.name == one) {
                    cx.fix(Fix::UseDevice {
                        from: step.device_id.clone(),
                        to: d.id.clone(),
                        to_name: d.name.clone(),
                    });
                }
            }
            continue;
        };

        // The command id must be one MM4 knows for this kind of device.
        if !catalog.is_empty()
            && catalog
                .knows(&device.class_name, &step.command_id)
                .is_none()
        {
            // We only know the ids used by the methods we have, so an unseen id
            // may still be valid (a command nobody has used yet).
            let level = if catalog.has_class(&device.class_name) {
                Level::Warning
            } else {
                Level::Note
            };
            cx.push(
                level,
                Some(i),
                "command",
                &step.command_id,
                format!(
                    "{}: command id {} isn't used by any {} step in the methods we have; check it opens",
                    step.command_name, step.command_id, device.class_name
                ),
                Vec::new(),
            );
        }

        // Tool named in the command, e.g. Aspirate(VVP96).
        if let Some(label) = step.device_label() {
            if let Some(comps) = inst.components.get(&device.name) {
                let tools = inst.names(&device.name, &TOOL_KINDS);
                if !tools.contains(&label) && !comps.iter().any(|c| c.name == label) {
                    cx.push(
                        Level::Error,
                        Some(i),
                        "tool",
                        label,
                        format!(
                            "{} needs the tool {label}, which {}.config doesn't define",
                            step.command_name, device.name
                        ),
                        tools.iter().map(|t| (*t).to_owned()).collect(),
                    );
                    cx.fix(Fix::AddTool {
                        device: device.name.clone(),
                        tool: label.to_owned(),
                    });
                } else if comps
                    .iter()
                    .find(|c| c.name == label)
                    .and_then(|c| c.settings.iter().find(|(k, _)| k == "Enabled"))
                    .is_some_and(|(_, v)| v.eq_ignore_ascii_case("false"))
                {
                    // MM4 treats a disabled tool as absent: the method won't
                    // open and the tool has no command menu (27 Nov 2026).
                    cx.push(
                        Level::Error,
                        Some(i),
                        "tool",
                        label,
                        format!(
                            "{} needs the tool {label}, which {}.config has disabled \
                             (<Enabled>false</Enabled>). MM4 won't open the method; enable it",
                            step.command_name, device.name
                        ),
                        Vec::new(),
                    );
                    cx.fix(Fix::EnableTool {
                        device: device.name.clone(),
                        tool: label.to_owned(),
                    });
                }
            }
        }

        check_parameters(&mut cx, i, step, &device.name);
    }

    check_blocks(&mut cx, method);
    for map in &method.worktable_resource_maps {
        check_resource_map(&mut cx, map);
    }
    mark_labware_steps(&mut cx, method);
    let mut out = cx.out;
    out.sort_by_key(|f| (f.level, f.step));
    out
}

/// The tool's `Type` setting in the device config, e.g. `MMVvpPipettor.MMVVP`.
fn tool_type<'a>(inst: &'a Instrument, device: &str, tool: &str) -> Option<&'a str> {
    inst.components
        .get(device)?
        .iter()
        .find(|c| c.name == tool)?
        .settings
        .iter()
        .find(|(k, _)| k == "Type")
        .map(|(_, v)| v.as_str())
}

fn check_parameters(cx: &mut Ctx<'_>, i: usize, step: &Step, device: &str) {
    // VVP pressure names only mean something on a VVP pipettor; other heads
    // (such as 96SV) give flow rates like "Normal - 100ul/s" in the same field.
    let vvp = step
        .device_label()
        .and_then(|t| tool_type(cx.inst, device, t))
        .is_some_and(|t| t.to_ascii_lowercase().contains("vvp"));
    for (key, what, list) in LIST_PARAMETERS {
        let Some(value) = text_param(step, key) else {
            continue;
        };
        if DEFAULTS.contains(&value.as_str()) || is_dynamic(&value) {
            continue;
        }
        if list == "VVPPressure" && !vvp {
            continue;
        }
        match cx.inst.list(list) {
            Some([]) => {
                // Nothing to check against: no list of this kind was read.
                cx.push(
                    Level::Note,
                    Some(i),
                    what,
                    &value,
                    format!("no {list} list is defined here (workspace or ProgramData), so {value:?} isn't checked"),
                    Vec::new(),
                );
            }
            Some(names) if !names.contains(&value) => {
                // A tip type named in a step is looked up when the step runs,
                // not when MM4 opens the method (LO491's "leak test - 300"
                // names DDX-96-300F, which its tip list doesn't have).
                let (level, when) = if list == "TipType" {
                    (Level::Warning, "; the step may fail when it runs")
                } else {
                    (Level::Error, "")
                };
                cx.push(
                    level,
                    Some(i),
                    what,
                    &value,
                    format!(
                        "{}: {key} {value:?} is not in the {list} list{when}",
                        step.command_name
                    ),
                    names.to_vec(),
                );
                cx.fix(Fix::Rename {
                    value: value.clone(),
                });
            }
            Some(_) => {}
            None => cx.push(
                Level::Note,
                Some(i),
                what,
                &value,
                format!("no {list} list here (workspace or ProgramData)"),
                Vec::new(),
            ),
        }
    }

    for (key, flag) in LOCATION_PARAMETERS {
        let Some(value) = text_param(step, key) else {
            continue;
        };
        if is_dynamic(&value) {
            continue;
        }
        // `_sourceByLocation` True: the value is a worktable location. False
        // or not set: it names a plate by its label in the layout ("gDNA",
        // "EB tips"), wherever that plate is (LO111's Move Plate steps).
        let by_location = match flag {
            None => true,
            Some(f) => step.parameter(f).and_then(Value::as_bool) == Some(true),
        };
        if by_location {
            check_location(cx, Some(i), device, None, &value);
        } else if !cx.layout_labels.contains(&value) && !is_location(cx, device, &value) {
            cx.push(
                Level::Warning,
                Some(i),
                "plate",
                &value,
                format!(
                    "{}: {key} {value:?} is neither a label in the method's worktable layout \
                     nor a location; the step may not find the plate when it runs",
                    step.command_name
                ),
                cx.layout_labels.clone(),
            );
        }
    }

    // Green Jeans reads a variable field as an expression (`Col_Sample + 1`);
    // MM4 only takes a variable's name there.
    for p in &step.parameters {
        let is_var_field = p.key.ends_with("Variable") || p.key == "VariableName";
        let Some(v) = p.value.as_ref().and_then(Value::as_text) else {
            continue;
        };
        if is_var_field && looks_like_expression(v) {
            cx.push(
                Level::Warning,
                Some(i),
                "expression",
                v,
                format!(
                    "{}: {} = {v:?} is an expression; Green Jeans runs it, but MM4 only takes a variable's name here",
                    step.command_name, p.key
                ),
                Vec::new(),
            );
        }
    }

    // The order axes home in names axes (and heads' plunger axes).
    if let Some(order) = text_param(step, "homeOrder").filter(|o| !is_dynamic(o)) {
        let known = cx.inst.names(device, &["Axis"]);
        let tools = cx.inst.names(device, &TOOL_KINDS);
        for name in order.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            if !known.contains(&name) && !tools.contains(&name) {
                cx.push(
                    Level::Warning,
                    Some(i),
                    "axis",
                    name,
                    format!(
                        "{}: homeOrder names {name:?}, which isn't an axis in {device}.config; homing may fail",
                        step.command_name
                    ),
                    known.iter().map(|k| (*k).to_owned()).collect(),
                );
            }
        }
    }

    // Axis parameters: "XL.axisSpeed", "ZL.enable", …
    let axes = cx.inst.names(device, &["Axis"]);
    let tools = cx.inst.names(device, &TOOL_KINDS);
    let mut seen = Vec::new();
    for p in &step.parameters {
        let Some((prefix, field)) = p.key.split_once('.') else {
            continue;
        };
        let is_well = prefix.len() == 3
            && prefix.as_bytes()[0].is_ascii_uppercase()
            && prefix[1..].bytes().all(|b| b.is_ascii_digit());
        if is_well || seen.contains(&prefix) || !cx.inst.components.contains_key(device) {
            continue;
        }
        seen.push(prefix);
        if !axes.contains(&prefix) && !tools.contains(&prefix) {
            cx.push(
                Level::Warning,
                Some(i),
                "axis",
                prefix,
                format!(
                    "{}: parameter {}.{field} names {prefix}, which {device}.config doesn't define",
                    step.command_name, prefix
                ),
                axes.iter().map(|a| (*a).to_owned()).collect(),
            );
        }
        if field == "axisSpeed" {
            if let Some(Value::Text(speed)) = &p.value {
                check_list(cx, i, step, "axis speed", "AxisSpeed", speed);
            }
        }
    }
}

fn check_list(
    cx: &mut Ctx<'_>,
    i: usize,
    step: &Step,
    what: &'static str,
    list: &str,
    value: &str,
) {
    if DEFAULTS.contains(&value) || is_dynamic(value) {
        return;
    }
    if let Some(names) = cx.inst.list(list) {
        if !names.is_empty() && !names.iter().any(|n| n == value) {
            cx.push(
                Level::Error,
                Some(i),
                what,
                value,
                format!(
                    "{}: {what} {value:?} is not in the {list} list",
                    step.command_name
                ),
                names.to_vec(),
            );
            cx.fix(Fix::Rename {
                value: value.to_owned(),
            });
        }
    }
}

/// Worktables are files named `<device>.<worktable>.Worktable.config`.
fn check_location(
    cx: &mut Ctx<'_>,
    step: Option<usize>,
    device: &str,
    worktable: Option<&str>,
    location: &str,
) {
    let tables: Vec<_> = cx
        .ws
        .worktables
        .iter()
        .filter(|w| {
            let (dev, table) = w.name.split_once('.').unwrap_or((w.name.as_str(), ""));
            dev == device && worktable.is_none_or(|t| t == table)
        })
        .collect();
    if tables.is_empty() {
        return; // reported once by the caller that knows the worktable
    }
    if !tables
        .iter()
        .any(|t| t.locations.iter().any(|l| l.name == location))
    {
        let available = tables
            .iter()
            .flat_map(|t| t.locations.iter().map(|l| l.name.clone()))
            .collect();
        cx.push(
            Level::Error,
            step,
            "location",
            location,
            format!("location {location} is not on {device}'s worktable"),
            available,
        );
        cx.fix(Fix::Rename {
            value: location.to_owned(),
        });
    }
}

fn simple_text<'n>(props: &'n [Property], name: &str) -> Option<&'n str> {
    props
        .iter()
        .find(|p| p.name == name)
        .and_then(|p| p.node.value())
        .and_then(Value::as_text)
}

fn check_resource_map(cx: &mut Ctx<'_>, map: &Node) {
    let props = map.properties();
    let device = simple_text(props, "DeviceName")
        .unwrap_or_default()
        .to_owned();
    let table = simple_text(props, "WorktableName")
        .unwrap_or_default()
        .to_owned();
    if cx.ws.devices.iter().all(|d| d.name != device) {
        cx.push(
            Level::Error,
            None,
            "device",
            &device,
            format!(
                "the method's worktable layout is for device {device:?}, which this workspace doesn't have. \
                 MM4 refuses to load it: \"has resource map(s) that are not part of this workspace configuration\""
            ),
            cx.ws.devices.iter().map(|d| d.name.clone()).collect(),
        );
        return;
    }
    let full = format!("{device}.{table}");
    if !cx.ws.worktables.iter().any(|w| w.name == full) {
        cx.push(
            Level::Error,
            None,
            "worktable",
            &table,
            format!(
                "the method's layout is for worktable {table:?}, but there is no {full}.Worktable.config. \
                 MM4 refuses to load it: \"has resource map(s) that are not part of this workspace configuration\""
            ),
            cx.ws.worktables.iter().map(|w| w.name.clone()).collect(),
        );
        return;
    }
    let Some(stacks) = map.get("ResourceStacks") else {
        return;
    };
    for stack in stacks.items() {
        let sp = stack.properties();
        let location = simple_text(sp, "LocationName")
            .unwrap_or_default()
            .to_owned();
        let labware = stack
            .get("LabwareStackElems")
            .map(Node::items)
            .unwrap_or_default();
        if labware.is_empty() {
            continue; // an empty position: nothing placed there
        }
        check_location(cx, None, &device, Some(&table), &location);
        for elem in labware {
            let ep = elem.properties();
            let name = simple_text(ep, "LabwareName")
                .unwrap_or_default()
                .to_owned();
            let id = simple_text(ep, "LabwareId").unwrap_or_default().to_owned();
            let category = simple_text(ep, "Category").unwrap_or_default().to_owned();
            // The label steps use for it, e.g. "IMCStips" or "SamplePlate".
            let label = simple_text(ep, "Name").unwrap_or_default().to_owned();
            // MM4 recognises labware by id (27 Nov 2026: it lists the id of
            // each one it refuses), tip boxes included.
            if cx
                .inst
                .labware
                .iter()
                .any(|l| l.id.eq_ignore_ascii_case(&id))
            {
                continue;
            }
            let same_name = cx.inst.labware.iter().find(|l| l.name == name);
            let available: Vec<String> = cx
                .inst
                .labware
                .iter()
                .filter(|l| {
                    l.list.contains(&format!("{category}Type"))
                        || category == "Plate" && l.list.contains("Labware")
                })
                .map(|l| l.name.clone())
                .collect();
            let message = match same_name {
                Some(l) => format!(
                    "{category} {name} (labelled {label:?}) at {location} has id {id}, but the {name} defined here \
                     has id {}. MM4 matches labware by id, so it refuses the method (fixable: relink by name)",
                    l.id
                ),
                None => format!(
                    "{category} {name} (labelled {label:?}, id {id}) at {location} is not defined here. \
                     MM4 refuses to load the method: \"unknown labware resources\""
                ),
            };
            let fix = if same_name.is_some() {
                Fix::Relink { name: name.clone() }
            } else {
                Fix::SwapLabware { name: name.clone() }
            };
            cx.push(Level::Error, None, "labware", &name, message, available);
            cx.fix(fix);
            cx.missing_labware
                .push((label, name, category, location.clone()));
        }
    }
}

/// The labels of everything placed in a method's worktable layout.
fn layout_labels(method: &Method) -> Vec<String> {
    fn walk(node: &Node, out: &mut Vec<String>) {
        if let Some(elems) = node.get("LabwareStackElems") {
            for e in elems.items() {
                if let Some(label) = simple_text(e.properties(), "Name") {
                    if !label.is_empty() && !out.iter().any(|l| l == label) {
                        out.push(label.to_owned());
                    }
                }
            }
        }
        for p in node.properties() {
            walk(&p.node, out);
        }
        for item in node.items() {
            walk(item, out);
        }
    }
    let mut out = Vec::new();
    for map in &method.worktable_resource_maps {
        walk(map, &mut out);
    }
    out
}

/// Whether a worktable of this device has a location with this name.
fn is_location(cx: &Ctx<'_>, device: &str, name: &str) -> bool {
    cx.ws.worktables.iter().any(|w| {
        w.name.split_once('.').is_some_and(|(d, _)| d == device)
            && w.locations.iter().any(|l| l.name == name)
    })
}

/// Mark the steps that use labware the layout couldn't place.
fn mark_labware_steps(cx: &mut Ctx<'_>, method: &Method) {
    let missing = std::mem::take(&mut cx.missing_labware);
    for (i, step) in method.steps.iter().enumerate() {
        for (label, name, category, location) in &missing {
            if label.is_empty() {
                continue;
            }
            let uses = step.parameters.iter().any(|p| match &p.value {
                Some(Value::Text(v)) => v == label,
                _ => false,
            });
            if uses {
                cx.push(
                    Level::Error,
                    Some(i),
                    "uses labware",
                    label,
                    format!("{} uses {label:?}, the {category} {name} at {location}, which isn't defined here", step.command_name),
                    Vec::new(),
                );
            }
        }
    }
}

/// What to change in a copy of the method.
#[derive(Debug, Clone, Default)]
pub struct Fixes {
    /// Old device id -> new device id.
    pub devices: Vec<(String, String)>,
    /// Exact text replacements in device-step parameters and the worktable
    /// layout (locations, profiles, labware names).
    pub renames: Vec<(String, String)>,
    /// Point labware at this workspace's definition of the same name.
    pub relink_labware: bool,
    /// Use another labware type the workspace defines: old type name -> new.
    pub labware: Vec<(String, String)>,
}

/// Fixes that need no choices: steps whose device is missing when the
/// workspace has exactly one device of the right kind, and labware whose
/// name exists here with another id.
pub fn automatic_fixes(method: &Method, ws: &Workspace, catalog: &CommandCatalog) -> Fixes {
    let mut fixes = Fixes {
        relink_labware: true,
        ..Fixes::default()
    };
    for step in &method.steps {
        if ws.device(&step.device_id).is_some()
            || fixes
                .devices
                .iter()
                .any(|(o, _)| o.eq_ignore_ascii_case(&step.device_id))
        {
            continue;
        }
        let classes = classes_for(catalog, step);
        let candidates: Vec<_> = ws
            .devices
            .iter()
            .filter(|d| classes.contains(&d.class_name))
            .collect();
        if let [one] = candidates.as_slice() {
            fixes.devices.push((step.device_id.clone(), one.id.clone()));
        }
    }
    fixes
}

/// Apply fixes to a copy of the method; returns the copy and what changed.
pub fn apply(method: &Method, inst: &Instrument, fixes: &Fixes) -> (Method, Vec<String>) {
    let mut m = method.clone();
    let mut changes = Vec::new();
    for (i, step) in m.steps.iter_mut().enumerate() {
        if let Some((_, new)) = fixes
            .devices
            .iter()
            .find(|(old, _)| old.eq_ignore_ascii_case(&step.device_id))
        {
            changes.push(format!(
                "step {i} {}: device {} -> {new}",
                step.command_name, step.device_id
            ));
            step.device_id.clone_from(new);
        }
        if step.device_id.to_lowercase().starts_with("05fb9ae8") {
            continue; // never rename inside MM4's own steps
        }
        for p in &mut step.parameters {
            if let Some(Value::Text(v)) = &mut p.value {
                if let Some((_, new)) = fixes.renames.iter().find(|(old, _)| old == v) {
                    changes.push(format!(
                        "step {i} {}: {} {v:?} -> {new:?}",
                        step.command_name, p.key
                    ));
                    v.clone_from(new);
                }
            }
        }
    }
    for map in &mut m.worktable_resource_maps {
        fix_node(map, inst, fixes, &mut changes);
    }
    (m, changes)
}

fn fix_node(node: &mut Node, inst: &Instrument, fixes: &Fixes, changes: &mut Vec<String>) {
    let (properties, items) = match node {
        Node::Complex { properties, .. } | Node::Dictionary { properties, .. } => {
            (properties, None)
        }
        Node::Collection {
            properties, items, ..
        } => (properties, Some(items)),
        Node::Null | Node::Simple { .. } => return,
    };
    let mut labware_name = simple_text(properties, "LabwareName").map(str::to_owned);
    // A labware swap: the type name, its id and (for tip boxes and waste)
    // its category all come from the new definition.
    if let Some((old, new)) = labware_name
        .as_ref()
        .and_then(|n| fixes.labware.iter().find(|(o, _)| o == n))
    {
        if let Some(def) = inst.labware.iter().find(|l| &l.name == new) {
            // The definition's own category (a liquid waste swapped for a
            // deep-well plate becomes a Plate); else the list it came from.
            let category = def
                .category
                .as_deref()
                .filter(|c| !c.is_empty())
                .or_else(|| {
                    if def.list.contains("TipboxType") {
                        Some("Tipbox")
                    } else if def.list.contains("WasteType") {
                        Some("Waste")
                    } else {
                        None
                    }
                });
            for p in properties.iter_mut() {
                if let Node::Simple {
                    value: Value::Text(v),
                    ..
                } = &mut p.node
                {
                    match p.name.as_str() {
                        "LabwareName" => v.clone_from(new),
                        "LabwareId" => v.clone_from(&def.id),
                        "Category" => {
                            if let Some(c) = category {
                                *v = c.to_owned();
                            }
                        }
                        _ => {}
                    }
                }
            }
            changes.push(format!(
                "worktable layout: labware {old:?} -> {new:?} (id {})",
                def.id
            ));
            labware_name = Some(new.clone());
        }
    }
    for p in properties.iter_mut() {
        if let Node::Simple {
            value: Value::Text(v),
            ..
        } = &mut p.node
        {
            let renamable = matches!(
                p.name.as_str(),
                "LocationName" | "DeviceName" | "WorktableName" | "LabwareName" | "Name"
            );
            if renamable {
                if let Some((_, new)) = fixes.renames.iter().find(|(old, _)| old == v) {
                    changes.push(format!("worktable layout: {} {v:?} -> {new:?}", p.name));
                    v.clone_from(new);
                }
            }
            if p.name == "LabwareId" && fixes.relink_labware {
                let name = labware_name.as_deref().unwrap_or_default();
                let known = inst.labware.iter().any(|l| l.id.eq_ignore_ascii_case(v));
                if let (false, Some(l)) = (known, inst.labware.iter().find(|l| l.name == name)) {
                    changes.push(format!("worktable layout: {name} id {v} -> {}", l.id));
                    v.clone_from(&l.id);
                }
            }
        }
        fix_node(&mut p.node, inst, fixes, changes);
    }
    for item in items.into_iter().flatten() {
        fix_node(item, inst, fixes, changes);
    }
}

/// Check a device's config file on its own and against the workspace:
/// references between components, files it names, worktables for its arms,
/// settings given twice, and whether the device is in `Workspace.config`.
pub fn check_device_config(ws: &Workspace, device: &str) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut push =
        |level, what: &'static str, name: &str, message: String, available: Vec<String>| {
            out.push(Finding {
                level,
                step: None,
                what,
                name: name.to_owned(),
                message,
                available,
                fix: None,
            });
        };
    let path = ws
        .folder
        .join("Configuration")
        .join(format!("{device}.config"));
    let comps = match crate::instrument::read_device_config(&path) {
        Ok(c) => c,
        Err(e) => {
            push(
                Level::Error,
                "file",
                device,
                format!("{}: {e}", path.display()),
                Vec::new(),
            );
            return out;
        }
    };
    // MM4 reads every child of the root as a component: comments break the
    // workspace ("An item with the same key has already been added. Param = ",
    // 27 Nov 2026). Our real Lynx.config files have none.
    let comments = crate::text::read_text(&path)
        .map(|t| t.matches("<!--").count())
        .unwrap_or(0);
    if comments > 0 {
        push(
            Level::Error,
            "comment",
            device,
            format!(
                "{device}.config has {comments} XML comment(s). MM4 can fail to load the workspace: \
                 \"An item with the same key has already been added. Param = \". Remove them"
            ),
            Vec::new(),
        );
    }
    if !ws.devices.iter().any(|d| d.name == device) {
        push(
            Level::Error,
            "device",
            device,
            format!(
                "{device}.config is here, but Workspace.config has no device named {device}: \
                 no method that uses a {device} can be opened in this workspace"
            ),
            ws.devices.iter().map(|d| d.name.clone()).collect(),
        );
    }
    let names = |kinds: &[&str]| -> Vec<String> {
        comps
            .iter()
            .filter(|c| kinds.contains(&c.kind.as_str()))
            .map(|c| c.name.clone())
            .collect()
    };
    let arms = names(&["GantryRobotArm"]);
    let axes = names(&["Axis"]);
    let tools = names(&TOOL_KINDS);
    let setting = |c: &crate::instrument::Component, key: &str| {
        c.settings
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .filter(|v| !v.is_empty())
    };
    for c in &comps {
        let label = format!("{} {}", c.kind, c.name);
        // A setting written twice: only one copy can take effect.
        let mut seen: Vec<(&str, &str)> = Vec::new();
        for (k, v) in &c.settings {
            match seen.iter().find(|(sk, _)| sk == k) {
                Some((_, first)) if first != v => push(
                    Level::Warning,
                    "setting",
                    k,
                    format!(
                        "{label}: {k} is set twice ({first}, then {v}); check which one MM4 uses"
                    ),
                    Vec::new(),
                ),
                Some(_) => {}
                None => seen.push((k, v)),
            }
        }
        if let Some(arm) = setting(c, "GantryRobotArm") {
            if !arms.contains(&arm) {
                push(
                    Level::Error,
                    "arm",
                    &arm,
                    format!("{label} is on arm {arm:?}, which isn't defined"),
                    arms.clone(),
                );
            }
        }
        for key in ["ZAxis", "XAxisName", "YAxisName"] {
            if let Some(axis) = setting(c, key) {
                if !axes.contains(&axis) {
                    push(
                        Level::Error,
                        "axis",
                        &axis,
                        format!("{label}: {key} {axis:?} isn't an axis here"),
                        axes.clone(),
                    );
                }
            }
        }
        if let Some(list) = setting(c, "ZAxisNames") {
            for axis in list.split(',').map(str::trim).filter(|a| !a.is_empty()) {
                if !axes.iter().any(|x| x == axis) {
                    push(
                        Level::Error,
                        "axis",
                        axis,
                        format!("{label}: ZAxisNames lists {axis:?}, which isn't an axis here"),
                        axes.clone(),
                    );
                }
            }
        }
        if let Some(tool) = setting(c, "ReferenceTool") {
            if !tools.contains(&tool) {
                push(
                    Level::Error,
                    "tool",
                    &tool,
                    format!("{label}: ReferenceTool {tool:?} isn't a tool here"),
                    tools.clone(),
                );
            }
        }
        for key in ["IniFile", "TipLoadDepthFile"] {
            if let Some(file) = setting(c, key) {
                if !ws.folder.join("Configuration").join(&file).is_file() {
                    push(
                        Level::Error,
                        "file",
                        &file,
                        format!("{label}: {key} {file:?} is not in Configuration/"),
                        Vec::new(),
                    );
                }
            }
        }
        if c.kind == "GantryRobotArm" {
            let table = format!("{device}.{}", c.name);
            if !ws.worktables.iter().any(|w| w.name == table) {
                push(
                    Level::Warning,
                    "worktable",
                    &table,
                    format!("arm {} has no {table}.Worktable.config, so methods can't place labware on it", c.name),
                    ws.worktables.iter().map(|w| w.name.clone()).collect(),
                );
            }
        }
    }
    out.sort_by_key(|f| f.level);
    out
}

/// If/End If and Begin Loop/Loop Until must pair up among the enabled steps.
/// MM4 1.4.9557 stops with "Object reference not set to an instance of an
/// object." on an If whose End If is disabled (our check 09, 27 Nov 2026).
fn check_blocks(cx: &mut Ctx<'_>, method: &Method) {
    let mut open: Vec<(usize, &str)> = Vec::new();
    for (i, s) in method.steps.iter().enumerate() {
        if s.device_label().is_some() {
            continue;
        }
        let command = s.command();
        let closes = match command {
            "End If" => Some("If"),
            "Loop Until" => Some("Begin Loop"),
            _ => None,
        };
        if !s.enabled {
            if closes.is_some() {
                // A disabled closer: does an enabled opener still need it?
                if open.last().is_some_and(|(_, o)| Some(*o) == closes) {
                    let (at, opener) = open.pop().unwrap_or((i, ""));
                    cx.push(
                        Level::Error,
                        Some(at),
                        "block",
                        opener,
                        format!(
                            "this {opener} is enabled but its {command} (step {i}) is disabled. MM4 stops at the \
                             {opener} with \"Object reference not set to an instance of an object.\" \
                             Enable step {i}, or disable step {at} too"
                        ),
                        Vec::new(),
                    );
                    cx.fix(Fix::EnableStep { step: i });
                }
            }
            continue;
        }
        match command {
            "If" | "Begin Loop" => {
                open.push((i, if command == "If" { "If" } else { "Begin Loop" }))
            }
            "End If" | "Loop Until" => match open.last() {
                Some((_, o)) if Some(*o) == closes => {
                    open.pop();
                }
                _ => cx.push(
                    Level::Error,
                    Some(i),
                    "block",
                    command,
                    format!(
                        "this {command} has no matching enabled {}",
                        closes.unwrap_or("block")
                    ),
                    Vec::new(),
                ),
            },
            _ => {}
        }
    }
    for (at, opener) in open {
        let closer = if opener == "If" {
            "End If"
        } else {
            "Loop Until"
        };
        cx.push(
            Level::Error,
            Some(at),
            "block",
            opener,
            format!("this {opener} has no {closer}"),
            Vec::new(),
        );
    }
}

/// Apply one finding's fix to a copy of the method. `choice` is the
/// replacement for `SwapLabware` and `Rename`; returns the copy and what changed.
pub fn apply_fix(
    method: &Method,
    inst: &Instrument,
    fix: &Fix,
    choice: Option<&str>,
) -> Result<(Method, Vec<String>), String> {
    let mut fixes = Fixes::default();
    match fix {
        Fix::UseDevice { from, to, .. } => fixes.devices.push((from.clone(), to.clone())),
        Fix::Relink { .. } => fixes.relink_labware = true,
        Fix::SwapLabware { name } => {
            let c = choice.ok_or("choose the labware to use instead")?;
            fixes.labware.push((name.clone(), c.to_owned()));
        }
        Fix::Rename { value } => {
            let c = choice.ok_or("choose the name to use instead")?;
            fixes.renames.push((value.clone(), c.to_owned()));
        }
        Fix::EnableStep { step } => {
            let mut m = method.clone();
            let s = m
                .steps
                .get_mut(*step)
                .ok_or_else(|| format!("no step {step}"))?;
            s.enabled = true;
            let change = format!("step {step} {} enabled", s.command_name);
            return Ok((m, vec![change]));
        }
        Fix::AddTool { tool, .. } | Fix::EnableTool { tool, .. } => {
            return Err(format!(
                "{tool} is fixed in the workspace (a copy with the tool), not the method"
            ));
        }
    }
    Ok(apply(method, inst, &fixes))
}

/// The values a step parameter can take here, for offering a list in an
/// editor: names from the workspace's and ProgramData's lists (motion
/// profiles, VVP pressures, gripper speeds, tip types), worktable
/// locations, or the labels in the method's layout. `None` when the
/// parameter is free text (or a number, or a variable).
pub fn choices_for(
    method: &Method,
    step: &Step,
    key: &str,
    ws: &Workspace,
    inst: &Instrument,
) -> Option<Vec<String>> {
    if let Some((_, _, list)) = LIST_PARAMETERS.iter().find(|(k, _, _)| *k == key) {
        let mut out: Vec<String> = vec!["Default".into()];
        out.extend(inst.list(list).unwrap_or(&[]).iter().cloned());
        return Some(out);
    }
    // Pipetting steps name their plate by its layout label.
    if key == "plate" {
        return Some(layout_labels(method));
    }
    let (_, flag) = LOCATION_PARAMETERS.iter().find(|(k, _)| *k == key)?;
    let by_location = match flag {
        None => true,
        Some(f) => step.parameter(f).and_then(Value::as_bool) == Some(true),
    };
    if !by_location {
        return Some(layout_labels(method));
    }
    let device = ws.device(&step.device_id).map(|d| d.name.clone())?;
    let mut out: Vec<String> = Vec::new();
    for w in &ws.worktables {
        if w.name.split_once('.').is_some_and(|(d, _)| d == device) {
            for l in &w.locations {
                if !out.contains(&l.name) {
                    out.push(l.name.clone());
                }
            }
        }
    }
    Some(out)
}

/// One piece of labware the method's layout puts on a worktable.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Placement {
    pub device: String,
    /// Worktable, e.g. `Left`.
    pub table: String,
    pub location: String,
    /// The label steps use for it, e.g. "SamplePlate".
    pub label: String,
    pub labware: String,
    pub category: String,
    /// Position in the stack at that location, from the bottom (0).
    pub level: usize,
    /// The workspace (or ProgramData) defines this labware, by id.
    pub known: bool,
}

/// Everything the method's worktable layout places, location by location.
pub fn placements(method: &Method, inst: &Instrument) -> Vec<Placement> {
    let mut out = Vec::new();
    for map in &method.worktable_resource_maps {
        let props = map.properties();
        let device = simple_text(props, "DeviceName")
            .unwrap_or_default()
            .to_owned();
        let table = simple_text(props, "WorktableName")
            .unwrap_or_default()
            .to_owned();
        let Some(stacks) = map.get("ResourceStacks") else {
            continue;
        };
        for stack in stacks.items() {
            let location = simple_text(stack.properties(), "LocationName")
                .unwrap_or_default()
                .to_owned();
            let elems = stack
                .get("LabwareStackElems")
                .map(Node::items)
                .unwrap_or_default();
            for (level, e) in elems.iter().enumerate() {
                let ep = e.properties();
                let id = simple_text(ep, "LabwareId").unwrap_or_default();
                out.push(Placement {
                    device: device.clone(),
                    table: table.clone(),
                    location: location.clone(),
                    label: simple_text(ep, "Name").unwrap_or_default().to_owned(),
                    labware: simple_text(ep, "LabwareName")
                        .unwrap_or_default()
                        .to_owned(),
                    category: simple_text(ep, "Category").unwrap_or_default().to_owned(),
                    level,
                    known: inst.labware.iter().any(|l| l.id.eq_ignore_ascii_case(id)),
                });
            }
        }
    }
    out
}

/// Text in a variable field that's an expression rather than a name.
fn looks_like_expression(v: &str) -> bool {
    let v = v.trim();
    !v.is_empty()
        && !(v.starts_with('#') && v.ends_with('#'))
        && v.chars()
            .any(|c| "+*/%^()".contains(c) || c == ' ' && v.contains(|c: char| "-+*/".contains(c)))
}

/// Settings a step carries that no step of the same command in the methods
/// learned from has. MM4's step windows don't show such settings (as with
/// heightVariable kept on 96SV steps, 27 Nov 2026), so they're easy to miss;
/// MM4 may ignore them or drop them when the method is saved.
pub fn unusual_parameters(
    method: &Method,
    ws: &Workspace,
    templates: &crate::templates::Templates,
) -> Vec<Finding> {
    let mut out = Vec::new();
    for (i, step) in method.steps.iter().enumerate() {
        let Some(dev) = ws.device(&step.device_id) else {
            continue;
        };
        let Some(t) = templates.get(&dev.class_name, &step.command_name) else {
            continue;
        };
        let mut odd = Vec::new();
        for p in &step.parameters {
            if p.key == "VID" {
                continue;
            }
            // Per-well keys (A01.volume): judge by their pattern.
            if let Some((well, rest)) = p.key.split_once('.') {
                let b = well.as_bytes();
                let is_well = b.len() == 3
                    && b[0].is_ascii_uppercase()
                    && b[1].is_ascii_digit()
                    && b[2].is_ascii_digit();
                if is_well {
                    if !t.per_well.is_empty()
                        && !t.per_well.iter().any(|w| w.ends_with(&format!(".{rest}")))
                    {
                        odd.push(p.key.clone());
                    }
                    continue;
                }
            }
            if !t.params.iter().any(|q| q.key == p.key) {
                odd.push(p.key.clone());
            }
        }
        if !odd.is_empty() {
            let n = odd.len();
            out.push(Finding {
                level: Level::Warning,
                step: Some(i),
                what: "setting",
                name: odd.join(", "),
                message: format!(
                    "{}: {} that no {} step in the methods learned from has ({}); MM4's window won't show {} — check it does what you expect",
                    step.command_name,
                    if n == 1 { "has a setting" } else { "has settings" },
                    step.command_name,
                    odd.join(", "),
                    if n == 1 { "it" } else { "them" }
                ),
                available: Vec::new(),
                fix: None,
            });
        }
    }
    out
}
