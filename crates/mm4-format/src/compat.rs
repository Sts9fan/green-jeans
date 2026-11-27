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
}

/// Parameters that name something from a workspace list, and which list.
const LIST_PARAMETERS: [(&str, &str, &str); 9] = [
    (
        "motionProfileName",
        "motion profile",
        "User.MotionProfile.config",
    ),
    (
        "_motionProfileName",
        "motion profile",
        "User.MotionProfile.config",
    ),
    (
        "preAspirateLLDMotionProfile",
        "motion profile",
        "User.MotionProfile.config",
    ),
    (
        "flowrateOrPressure",
        "VVP pressure",
        "User.VVPPressure.config",
    ),
    (
        "flowrateOrPressure1",
        "VVP pressure",
        "User.VVPPressure.config",
    ),
    (
        "preAspirateLLDVVPParam",
        "VVP pressure",
        "User.VVPPressure.config",
    ),
    (
        "_speedProfileName",
        "gripper speed",
        "User.GripperSpeed.config",
    ),
    ("_speedProfile", "gripper speed", "User.GripperSpeed.config"),
    ("tipTypeName", "tip type", "User.TipType.config"),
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
        });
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
                }
            }
        }

        check_parameters(&mut cx, i, step, &device.name);
    }

    check_blocks(&mut cx, method);
    for map in &method.worktable_resource_maps {
        check_resource_map(&mut cx, map);
    }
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
    // (such as 96ST) give flow rates like "Normal - 100ul/s" in the same field.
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
        if list == "User.VVPPressure.config" && !vvp {
            continue;
        }
        match cx.inst.list(list) {
            Some([]) => {
                // Tip types are built into MM4 when the list is empty.
                cx.push(
                    Level::Note,
                    Some(i),
                    what,
                    &value,
                    format!("{list} is empty here, so {value:?} isn't checked"),
                    Vec::new(),
                );
            }
            Some(names) if !names.contains(&value) => {
                cx.push(
                    Level::Error,
                    Some(i),
                    what,
                    &value,
                    format!("{}: {key} {value:?} is not in {list}", step.command_name),
                    names.to_vec(),
                );
            }
            Some(_) => {}
            None => cx.push(
                Level::Note,
                Some(i),
                what,
                &value,
                format!("this workspace has no {list}"),
                Vec::new(),
            ),
        }
    }

    for (key, flag) in LOCATION_PARAMETERS {
        let Some(value) = text_param(step, key) else {
            continue;
        };
        if is_dynamic(&value)
            || flag.is_some_and(|f| step.parameter(f).and_then(Value::as_bool) == Some(false))
        {
            continue;
        }
        check_location(cx, Some(i), device, None, &value);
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
                check_list(cx, i, step, "axis speed", "User.AxisSpeed.config", speed);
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
                format!("{}: {what} {value:?} is not in {list}", step.command_name),
                names.to_vec(),
            );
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
            let name = simple_text(ep, "LabwareName").unwrap_or_default();
            let id = simple_text(ep, "LabwareId").unwrap_or_default();
            let category = simple_text(ep, "Category").unwrap_or_default();
            if cx
                .inst
                .labware
                .iter()
                .any(|l| l.id.eq_ignore_ascii_case(id))
            {
                continue;
            }
            let same_name = cx.inst.labware.iter().find(|l| l.name == name);
            let (level, message) = match (same_name, category) {
                (Some(l), _) => (
                    Level::Warning,
                    format!("{name} at {location} has id {id}, but this workspace's {name} has id {} (fixable)", l.id),
                ),
                (None, "Tipbox") => (
                    Level::Note,
                    format!("tip box {name} at {location} isn't in any labware list here (tip boxes may be built into MM4)"),
                ),
                (None, _) => (
                    Level::Error,
                    format!(
                        "{category} labware {name} at {location} is not defined in this workspace's labware lists. \
                         MM4 refuses to load it: \"unknown labware resources\""
                    ),
                ),
            };
            cx.push(level, None, "labware", name, message, Vec::new());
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
    let labware_name = simple_text(properties, "LabwareName").map(str::to_owned);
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
