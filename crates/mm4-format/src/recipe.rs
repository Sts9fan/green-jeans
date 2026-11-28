//! Method recipes: a plain-text form of a method that people, scripts and
//! agents can write, review and keep in git. `export` turns a method into a
//! recipe; `parse` and `assemble` turn a recipe back into a method.
//!
//! ```text
//! # Green Jeans recipe 1
//! name = IMCStips_1mL
//! description = "Transfer with 96SV tips"
//! base = IMCStips_1mL.base.met
//!
//! 0. Expression @Logic
//!     Expression = 1
//!     AssignToVariable = Col_Sample
//! 7. Set Tip Type(96SV) @Lynx
//!     tipTypeName = DDX-96-1250F
//! 14. Begin Loop @Logic
//!   15. Aspirate(96SV) @Lynx
//!       height = 70
//!       A01.volume = 100
//!   16. (off) Wait @Logic
//! ```
//!
//! - A step is a line `Command @Device`; the lines after it set its
//!   parameters, `key = value`. Step numbers (`13.`) and indentation are only
//!   for reading: they are ignored, so steps can be added and moved freely.
//!   `(off)` marks a disabled step.
//! - Parameters not listed keep their usual value (learned from real
//!   methods, like **Add step**); `- key` removes one. A value's type comes
//!   from the command; `key [Double] = 70` gives it when the command has no
//!   such parameter. `"…"` quotes a value with spaces at the ends, an empty
//!   one, or one that starts with a quote; `null` is no value.
//! - `@Device` is a device name in the workspace, or `@{guid}` for a device
//!   it doesn't have. Steps get the workspace's spelling of the device id
//!   (some methods have it in another case; MM4 reads either). `@id`, `@estimate` and `@other` lines record step
//!   details that differ from the usual (rare).
//! - `base` names a method file (steps ignored) holding the worktable layout
//!   and settings; without one, a new method's settings are used.
//! - `user-permission = true` sets the method's "User Permission Level" flag
//!   (MM4 needs it to start the method remotely); `sub-method-only = true`
//!   marks a method that only runs inside another.
//! - Lines starting with `#` are comments.

use crate::method::{Method, Step};
use crate::object::{Node, Property};
use crate::templates::Templates;
use crate::value::Value;
use crate::workspace::Workspace;
use crate::Parameter;

/// The first line of every recipe.
pub const HEADER: &str = "# Green Jeans recipe 1";

/// Short names for the common .NET types, as written in `[…]`.
const TYPES: [(&str, &str); 8] = [
    ("String", "System.String, mscorlib"),
    ("Boolean", "System.Boolean, mscorlib"),
    ("Byte", "System.Byte, mscorlib"),
    ("Int16", "System.Int16, mscorlib"),
    ("Int32", "System.Int32, mscorlib"),
    ("UInt32", "System.UInt32, mscorlib"),
    ("Double", "System.Double, mscorlib"),
    ("Guid", "System.Guid, mscorlib"),
];

fn short_type(full: &str) -> String {
    TYPES
        .iter()
        .find(|(_, f)| *f == full)
        .map_or_else(|| full.to_owned(), |(s, _)| (*s).to_owned())
}

fn full_type(short: &str) -> String {
    TYPES
        .iter()
        .find(|(s, _)| *s == short)
        .map_or_else(|| short.to_owned(), |(_, f)| (*f).to_owned())
}

/// A recipe as written, before it's matched to a workspace.
#[derive(Debug, Clone, PartialEq)]
pub struct Recipe {
    pub name: Option<String>,
    pub description: Option<String>,
    pub base: Option<String>,
    /// MM4's "User Permission Level" flag (needed to start it remotely).
    pub user_permission: Option<bool>,
    pub sub_method_only: Option<bool>,
    pub steps: Vec<RecipeStep>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecipeStep {
    /// Line number in the recipe (from 1), for messages.
    pub line: usize,
    pub command_name: String,
    /// A device name, or `{guid}`.
    pub device: String,
    pub enabled: bool,
    pub set: Vec<SetParam>,
    pub remove: Vec<String>,
    pub id: Option<String>,
    /// `Some(None)`: no estimate time.
    pub estimate: Option<Option<f64>>,
    /// Raw step properties, as `name=value` pairs of simple properties.
    pub other: Option<Vec<(String, Option<String>, String)>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SetParam {
    pub key: String,
    /// Full .NET type, when given.
    pub type_name: Option<String>,
    /// `None` is `null`.
    pub value: Option<String>,
}

// ---------------------------------------------------------------- values

fn needs_quotes(v: &str) -> bool {
    v.is_empty()
        || v.trim() != v
        || v.starts_with('"')
        || v == "null"
        || v.chars().any(|c| c.is_control())
}

fn quote(v: &str) -> String {
    let mut out = String::from("\"");
    for c in v.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn write_value(v: &str) -> String {
    if needs_quotes(v) {
        quote(v)
    } else {
        v.to_owned()
    }
}

/// A written value: `null`, `"quoted"`, or the text as it is.
fn read_value(text: &str) -> Result<Option<String>, String> {
    if text == "null" {
        return Ok(None);
    }
    let Some(body) = text.strip_prefix('"') else {
        return Ok(Some(text.to_owned()));
    };
    let body = body
        .strip_suffix('"')
        .ok_or("a quoted value must end with \"")?;
    let mut out = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            if c == '"' {
                return Err("a \" inside a quoted value must be written \\\"".into());
            }
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('u') => {
                let rest: String = chars.by_ref().take_while(|&c| c != '}').collect();
                let hex = rest.strip_prefix('{').ok_or("\\u must be \\u{hex}")?;
                let n = u32::from_str_radix(hex, 16).map_err(|_| "bad \\u{…}")?;
                out.push(char::from_u32(n).ok_or("bad \\u{…}")?);
            }
            _ => return Err("unknown escape in a quoted value".into()),
        }
    }
    Ok(Some(out))
}

// ---------------------------------------------------------------- export

/// How a step would be built from its command's usual values, the baseline
/// a recipe step is written against.
fn baseline(templates: &Templates, ws: &Workspace, step: &Step) -> Step {
    let built = ws
        .device(&step.device_id)
        .and_then(|d| templates.get(&d.class_name, &step.command_name))
        .and_then(|t| t.build(&step.device_id, &[]).ok());
    built.unwrap_or_else(|| Step {
        device_id: step.device_id.clone(),
        command_id: String::new(),
        command_name: step.command_name.clone(),
        enabled: true,
        estimate_time: None,
        parameters: Vec::new(),
        other: Vec::new(),
    })
}

/// Block depth of each step (If … End If, Begin Loop … Loop Until, …).
fn depths(m: &Method) -> Vec<usize> {
    let mut out = Vec::with_capacity(m.steps.len());
    let mut depth = 0usize;
    for s in &m.steps {
        let c = s.command();
        let closes = matches!(
            c,
            "End If" | "Loop Until" | "End Loop" | "End While" | "Else"
        );
        if closes {
            depth = depth.saturating_sub(1);
        }
        out.push(depth);
        let opens = matches!(
            c,
            "If" | "Begin Loop" | "Loop" | "While" | "Else" | "For Each"
        );
        if opens {
            depth += 1;
        }
    }
    out
}

/// The simple properties of a step's `other` list, or `None` when any is
/// not a simple property (it can't be written in a recipe).
fn simple_props(props: &[Property]) -> Option<Vec<(String, Option<String>, String)>> {
    props
        .iter()
        .map(|p| match &p.node {
            Node::Simple { value, type_name } => {
                Some((p.name.clone(), type_name.clone(), value.raw()))
            }
            _ => None,
        })
        .collect()
}

/// Write a method as a recipe. With `full`, every parameter is written (the
/// recipe then doesn't depend on what the usual values are); otherwise only
/// those that differ from the usual. `base` is the name to give for the
/// layout-and-settings file, when the method needs one (see `needs_base`).
pub fn export(
    m: &Method,
    ws: &Workspace,
    templates: &Templates,
    full: bool,
    base: Option<&str>,
) -> Result<String, String> {
    let mut out = String::new();
    out.push_str(HEADER);
    out.push('\n');
    if !m.name.is_empty() {
        out.push_str(&format!("name = {}\n", write_value(&m.name)));
    }
    if !m.description.is_empty() {
        out.push_str(&format!("description = {}\n", write_value(&m.description)));
    }
    if m.user_permission {
        out.push_str("user-permission = true\n");
    }
    if m.sub_method_only {
        out.push_str("sub-method-only = true\n");
    }
    if let Some(b) = base {
        out.push_str(&format!("base = {}\n", write_value(b)));
    }
    let depth = depths(m);
    for (i, s) in m.steps.iter().enumerate() {
        out.push('\n');
        let pad = "  ".repeat(depth.get(i).copied().unwrap_or(0));
        let device = match ws.device(&s.device_id) {
            Some(d) => d.name.clone(),
            None => format!("{{{}}}", s.device_id),
        };
        out.push_str(&format!(
            "{pad}{i}. {}{} @{device}\n",
            if s.enabled { "" } else { "(off) " },
            s.command_name
        ));
        let pad = format!("{pad}    ");
        let base_step = baseline(templates, ws, s);
        if s.command_id != base_step.command_id {
            out.push_str(&format!("{pad}@id = {}\n", s.command_id));
        }
        if s.estimate_time != base_step.estimate_time {
            let v = s
                .estimate_time
                .map_or("none".to_owned(), |t| Value::Double(t).raw());
            out.push_str(&format!("{pad}@estimate = {v}\n"));
        }
        if s.other != base_step.other {
            let props = simple_props(&s.other).ok_or_else(|| {
                format!(
                    "step {i} {}: has step properties a recipe can't hold",
                    s.command_name
                )
            })?;
            for (name, ty, value) in props {
                let ty = ty
                    .map(|t| format!(" [{}]", short_type(&t)))
                    .unwrap_or_default();
                out.push_str(&format!(
                    "{pad}@other {name}{ty} = {}\n",
                    write_value(&value)
                ));
            }
            if s.other.is_empty() {
                out.push_str(&format!("{pad}@other none\n"));
            }
        }
        for p in &s.parameters {
            let usual = base_step.parameters.iter().find(|b| b.key == p.key);
            if !full && usual.is_some_and(|b| b.value == p.value) {
                continue;
            }
            // The type is given when the usual value's type isn't the same.
            let ty = match (&p.value, usual.and_then(|b| b.value.as_ref())) {
                (Some(v), Some(u)) if v.type_name() == u.type_name() => String::new(),
                (Some(v), None) if usual.is_some() && matches!(v, Value::Text(_)) => String::new(),
                (Some(v), _) => format!(" [{}]", short_type(v.type_name())),
                (None, None) => " [String]".to_owned(),
                (None, _) => String::new(),
            };
            let value = p
                .value
                .as_ref()
                .map_or("null".to_owned(), |v| write_value(&v.raw()));
            out.push_str(&format!("{pad}{}{ty} = {value}\n", p.key));
        }
        for b in &base_step.parameters {
            if !s.parameters.iter().any(|p| p.key == b.key) {
                out.push_str(&format!("{pad}- {}\n", b.key));
            }
        }
    }
    Ok(out)
}

/// An empty method with the settings MM4 gives a new one.
pub fn empty_method() -> Method {
    Method {
        name: String::new(),
        description: String::new(),
        steps: Vec::new(),
        worktable_resource_maps: Vec::new(),
        sub_method_only: false,
        user_permission: false,
        plate_index: Some(-1),
        plate_name: String::new(),
        schedule_id: String::new(),
        uses_links: Some(false),
        has_complete_worktable: Some(false),
        email: Some(crate::method::EmailSettings {
            send: false,
            use_global_settings: true,
            sender: String::new(),
            smtp_server: String::new(),
            smtp_port: Some(587),
            smtp_user: String::new(),
            smtp_password: crate::method::Secret::default(),
            smtp_enable_ssl: true,
            recipients: String::new(),
            in_test_mode: false,
            on_start: false,
            on_pause_or_error: false,
            on_finish: false,
        }),
        other: Vec::new(),
    }
}

/// The method without its steps, name and description: what a `base` file
/// holds. `None` when that's just a new method's settings (no base needed).
pub fn needs_base(m: &Method) -> Option<Method> {
    let mut b = m.clone();
    b.steps.clear();
    b.name.clear();
    b.description.clear();
    // The recipe's own header carries these two.
    let mut plain = b.clone();
    plain.user_permission = false;
    plain.sub_method_only = false;
    (plain != empty_method()).then_some(b)
}

// ---------------------------------------------------------------- parse

/// Read a recipe. Errors name the line.
pub fn parse(text: &str) -> Result<Recipe, String> {
    let mut r = Recipe {
        name: None,
        description: None,
        base: None,
        user_permission: None,
        sub_method_only: None,
        steps: Vec::new(),
    };
    for (n, raw) in text.lines().enumerate() {
        let line_no = n + 1;
        let err = |e: String| format!("line {line_no}: {e}");
        let line = raw.trim_end_matches('\r').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let is_step = line.contains(" @") && !line.contains(" = ");
        let Some(step) = r.steps.last_mut() else {
            // Header lines, until the first step.
            if is_step {
                r.steps.push(step_line(line, line_no).map_err(err)?);
                continue;
            }
            let (key, value) = line
                .split_once(" = ")
                .map(|(k, v)| (k.trim(), v.trim_start()))
                .or_else(|| line.strip_suffix(" =").map(|k| (k.trim(), "")))
                .ok_or_else(|| {
                    err(format!(
                        "expected `name = …`, `description = …`, `base = …`, `user-permission = …` or a step, not {line:?}"
                    ))
                })?;
            let v = read_value(value).map_err(err)?.unwrap_or_default();
            match key {
                "name" => r.name = Some(v),
                "description" => r.description = Some(v),
                "base" => r.base = Some(v),
                "user-permission" | "sub-method-only" => {
                    let b = match v.to_ascii_lowercase().as_str() {
                        "true" | "yes" => true,
                        "false" | "no" => false,
                        _ => return Err(err(format!("{key} is true or false, not {v:?}"))),
                    };
                    if key == "user-permission" {
                        r.user_permission = Some(b);
                    } else {
                        r.sub_method_only = Some(b);
                    }
                }
                _ => return Err(err(format!("unknown setting {key:?}"))),
            }
            continue;
        };
        if let Some(key) = line.strip_prefix("- ") {
            step.remove.push(key.trim().to_owned());
            continue;
        }
        if let Some(rest) = line.strip_prefix('@') {
            meta_line(step, rest).map_err(err)?;
            continue;
        }
        match line
            .split_once(" = ")
            .or_else(|| line.strip_suffix(" =").map(|k| (k, "")))
        {
            Some((left, value)) => {
                let (key, type_name) = key_and_type(left.trim());
                step.set.push(SetParam {
                    key,
                    type_name,
                    value: read_value(value.trim_start()).map_err(err)?,
                });
            }
            None if line.contains(" @") => r.steps.push(step_line(line, line_no).map_err(err)?),
            None => {
                return Err(err(format!(
                    "expected `key = value` or a step `Command @Device`, not {line:?}"
                )))
            }
        }
    }
    Ok(r)
}

/// `key [Type]` → (key, full type).
fn key_and_type(left: &str) -> (String, Option<String>) {
    if let Some(inner) = left.strip_suffix(']') {
        if let Some(open) = inner.rfind(" [") {
            return (
                inner[..open].trim().to_owned(),
                Some(full_type(&inner[open + 2..])),
            );
        }
    }
    (left.to_owned(), None)
}

/// `13. (off) Aspirate(96SV) @Lynx`
fn step_line(line: &str, line_no: usize) -> Result<RecipeStep, String> {
    let mut rest = line;
    // Optional "13." number.
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && rest[digits..].starts_with('.') {
        rest = rest[digits + 1..].trim_start();
    }
    let enabled = match rest.strip_prefix("(off)") {
        Some(r) => {
            rest = r.trim_start();
            false
        }
        None => true,
    };
    let (command, device) = rest
        .rsplit_once(" @")
        .ok_or_else(|| format!("a step is `Command @Device`, not {line:?}"))?;
    let (command, device) = (command.trim(), device.trim());
    if command.is_empty() || device.is_empty() {
        return Err(format!("a step is `Command @Device`, not {line:?}"));
    }
    Ok(RecipeStep {
        line: line_no,
        command_name: command.to_owned(),
        device: device.to_owned(),
        enabled,
        set: Vec::new(),
        remove: Vec::new(),
        id: None,
        estimate: None,
        other: None,
    })
}

fn meta_line(step: &mut RecipeStep, rest: &str) -> Result<(), String> {
    if let Some(v) = rest.strip_prefix("id = ") {
        step.id = Some(v.trim().to_owned());
    } else if let Some(v) = rest.strip_prefix("estimate = ") {
        let v = v.trim();
        step.estimate = Some(if v == "none" {
            None
        } else {
            Some(match Value::parse(Some("System.Double"), v) {
                Value::Double(d) => d,
                _ => return Err(format!("@estimate {v:?} isn't a number")),
            })
        });
    } else if rest.trim() == "other none" {
        step.other = Some(Vec::new());
    } else if let Some(v) = rest.strip_prefix("other ") {
        let (left, value) = v
            .split_once(" = ")
            .ok_or("@other is `@other Name = value`")?;
        let (name, ty) = key_and_type(left.trim());
        let value = read_value(value.trim_start())?.unwrap_or_default();
        step.other
            .get_or_insert_with(Vec::new)
            .push((name, ty, value));
    } else {
        return Err(format!("unknown step detail @{rest}"));
    }
    Ok(())
}

// ---------------------------------------------------------------- assemble

/// Turn a recipe into a method for this workspace. `base` holds the layout
/// and settings (its steps are replaced). Returns the method and notes
/// (e.g. parameters given a type because the command doesn't have them).
pub fn assemble(
    r: &Recipe,
    ws: &Workspace,
    templates: &Templates,
    base: Option<Method>,
) -> Result<(Method, Vec<String>), String> {
    let mut m = base.unwrap_or_else(empty_method);
    let mut notes = Vec::new();
    if let Some(n) = &r.name {
        m.name.clone_from(n);
    }
    if let Some(u) = r.user_permission {
        m.user_permission = u;
    }
    if let Some(u) = r.sub_method_only {
        m.sub_method_only = u;
    }
    if let Some(d) = &r.description {
        m.description.clone_from(d);
    }
    m.steps.clear();
    for rs in &r.steps {
        let err = |e: String| format!("line {}: {} @{}: {e}", rs.line, rs.command_name, rs.device);
        let device_id = match rs
            .device
            .strip_prefix('{')
            .and_then(|d| d.strip_suffix('}'))
        {
            Some(id) => id.to_owned(),
            None => ws
                .devices
                .iter()
                .find(|d| d.name == rs.device)
                .map(|d| d.id.clone())
                .ok_or_else(|| {
                    let names: Vec<&str> = ws.devices.iter().map(|d| d.name.as_str()).collect();
                    err(format!(
                        "the workspace has no device {:?}; it has {}",
                        rs.device,
                        names.join(", ")
                    ))
                })?,
        };
        let probe = Step {
            device_id: device_id.clone(),
            command_id: String::new(),
            command_name: rs.command_name.clone(),
            enabled: true,
            estimate_time: None,
            parameters: Vec::new(),
            other: Vec::new(),
        };
        let mut s = baseline(templates, ws, &probe);
        if s.command_id.is_empty() && rs.id.is_none() {
            return Err(err(
                "no step like this in the methods learned from; give its command @id".into(),
            ));
        }
        s.enabled = rs.enabled;
        if let Some(id) = &rs.id {
            s.command_id.clone_from(id);
            for p in &mut s.parameters {
                if p.key == "VID" {
                    p.value = Some(Value::Guid(id.clone()));
                }
            }
        }
        if let Some(e) = rs.estimate {
            s.estimate_time = e;
        }
        if let Some(props) = &rs.other {
            s.other = props
                .iter()
                .map(|(name, ty, value)| Property {
                    name: name.clone(),
                    node: Node::Simple {
                        type_name: ty.clone(),
                        value: Value::parse(ty.as_deref(), value),
                    },
                })
                .collect();
        }
        for key in &rs.remove {
            let before = s.parameters.len();
            s.parameters.retain(|p| &p.key != key);
            if s.parameters.len() == before {
                notes.push(format!(
                    "line {}: - {key}: there's no such parameter",
                    rs.line
                ));
            }
        }
        for sp in &rs.set {
            let existing = s.parameters.iter().position(|p| p.key == sp.key);
            let ty = sp.type_name.clone().or_else(|| {
                existing
                    .and_then(|i| s.parameters[i].value.as_ref())
                    .map(|v| v.type_name().to_owned())
            });
            let value = match &sp.value {
                None => None,
                Some(text) => {
                    let v = Value::parse(ty.as_deref(), text);
                    if let Value::Unparsed { type_name, .. } = &v {
                        return Err(err(format!(
                            "{} = {text:?} isn't a valid {}",
                            sp.key,
                            short_type(type_name)
                        )));
                    }
                    Some(v)
                }
            };
            match existing {
                Some(i) => s.parameters[i].value = value,
                None => {
                    if sp.type_name.is_none() {
                        let keys: Vec<&str> = s
                            .parameters
                            .iter()
                            .map(|p| p.key.as_str())
                            .filter(|k| *k != "VID" && !k.contains('.'))
                            .collect();
                        return Err(err(format!(
                            "{} has no parameter {:?} (a new one needs its type, e.g. `{} [String] = …`); it has: {}",
                            rs.command_name,
                            sp.key,
                            sp.key,
                            keys.join(", ")
                        )));
                    }
                    s.parameters.push(Parameter {
                        key: sp.key.clone(),
                        value,
                    });
                }
            }
        }
        m.steps.push(s);
    }
    Ok((m, notes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_round_trip() -> Result<(), String> {
        for v in [
            "",
            " a",
            "null",
            "\"q\"",
            "a\nb",
            "x = y",
            "tab\there",
            "100;Std",
        ] {
            assert_eq!(read_value(&write_value(v))?, Some(v.to_owned()), "{v:?}");
        }
        assert_eq!(read_value("null")?, None);
        Ok(())
    }

    #[test]
    fn reads_steps_and_parameters() -> Result<(), String> {
        let r = parse(
            "# Green Jeans recipe 1\nname = T\n\n3. (off) Aspirate(96SV) @Lynx\n    height = 70\n    \
             speed [Double] = 1.5\n    - old\n    @estimate = none\nWait @{0123}\n",
        )?;
        assert_eq!(r.name.as_deref(), Some("T"));
        assert_eq!(r.steps.len(), 2);
        let s = &r.steps[0];
        assert!(!s.enabled);
        assert_eq!(s.command_name, "Aspirate(96SV)");
        assert_eq!(s.device, "Lynx");
        assert_eq!(s.set.len(), 2);
        assert_eq!(
            s.set[1].type_name.as_deref(),
            Some("System.Double, mscorlib")
        );
        assert_eq!(s.remove, vec!["old".to_owned()]);
        assert_eq!(s.estimate, Some(None));
        assert_eq!(r.steps[1].device, "{0123}");
        assert!(parse("name = T\nnonsense here\n").is_err());
        let r = parse("user-permission = true\nsub-method-only = no\nWait @Logic\n")?;
        assert_eq!(
            (r.user_permission, r.sub_method_only),
            (Some(true), Some(false))
        );
        assert!(parse("user-permission = maybe\n").is_err());
        Ok(())
    }
}
