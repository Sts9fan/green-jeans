//! Methods (`.met` files).

use crate::error::{Error, Result};
use crate::object::{Node, Property};
use crate::text::read_text;
use crate::value::Value;
use serde::{Serialize, Serializer};
use std::path::Path;

/// The root object type of every method file seen so far.
pub const METHOD_TYPE: &str = "MethodManager.Data.Dto.MethodDto";

/// A method: an ordered list of steps plus its settings.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Method {
    pub name: String,
    pub description: String,
    pub steps: Vec<Step>,
    /// Which labware sits where on the worktable; kept as the raw object tree
    /// until the runner needs it.
    pub worktable_resource_maps: Vec<Node>,
    /// Only runs as a sub-method of another method.
    pub sub_method_only: bool,
    pub user_permission: bool,
    pub plate_index: Option<i64>,
    pub plate_name: String,
    pub schedule_id: String,
    pub uses_links: Option<bool>,
    pub has_complete_worktable: Option<bool>,
    /// Missing in older files.
    pub email: Option<EmailSettings>,
    /// Properties this reader doesn't know, kept so nothing is lost.
    pub other: Vec<Property>,
}

/// One step of a method: a command sent to a device.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Step {
    /// The device in the workspace (`Workspace.config`) that runs the step.
    pub device_id: String,
    /// The step's own id; parameters repeat it as `VID`.
    pub command_id: String,
    /// As shown in MM4, e.g. `Aspirate(VVP96)` or `Temperature (thetaTemp-1)`.
    pub command_name: String,
    pub enabled: bool,
    pub estimate_time: Option<f64>,
    /// In file order; keys may repeat per channel (`A01.volume`, `B01.volume`, …).
    pub parameters: Vec<Parameter>,
    pub other: Vec<Property>,
}

/// One named parameter of a step.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Parameter {
    pub key: String,
    /// `None` when the file stores `<Null/>`.
    pub value: Option<Value>,
}

/// E-mail notification settings saved with a method.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EmailSettings {
    pub send: bool,
    pub use_global_settings: bool,
    pub sender: String,
    pub smtp_server: String,
    pub smtp_port: Option<i64>,
    pub smtp_user: String,
    pub smtp_password: Secret,
    pub smtp_enable_ssl: bool,
    pub recipients: String,
    pub in_test_mode: bool,
    pub on_start: bool,
    pub on_pause_or_error: bool,
    pub on_finish: bool,
}

/// A stored secret. It never appears in `Debug` or serialised output.
#[derive(Clone, PartialEq, Default)]
pub struct Secret(String);

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_empty() {
            "\"\""
        } else {
            "<redacted>"
        })
    }
}

impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(if self.0.is_empty() { "" } else { "<redacted>" })
    }
}

impl Step {
    /// The command part of the name: `Aspirate` for `Aspirate(VVP96)`.
    pub fn command(&self) -> &str {
        split_command_name(&self.command_name).0
    }

    /// The device label in the name: `VVP96` for `Aspirate(VVP96)`.
    pub fn device_label(&self) -> Option<&str> {
        split_command_name(&self.command_name).1
    }

    /// The first parameter with this key.
    pub fn parameter(&self, key: &str) -> Option<&Value> {
        self.parameters
            .iter()
            .find(|p| p.key == key)
            .and_then(|p| p.value.as_ref())
    }
}

/// Split `Aspirate(VVP96)` or `Temperature (thetaTemp-1)` into the command and
/// the device label. Names without a trailing `(…)`, such as `If`, have no label.
pub fn split_command_name(name: &str) -> (&str, Option<&str>) {
    if let Some(inner) = name.strip_suffix(')') {
        if let Some(open) = inner.rfind('(') {
            let label = &inner[open + 1..];
            let command = inner[..open].trim_end();
            if !label.is_empty() && !command.is_empty() {
                return (command, Some(label));
            }
        }
    }
    (name, None)
}

impl Method {
    /// Read a `.met` file.
    pub fn read(path: &Path) -> Result<Method> {
        let text = read_text(path)?;
        Method::parse(&text).map_err(|e| e.in_file(path))
    }

    /// Parse the text of a `.met` file.
    pub fn parse(text: &str) -> Result<Method> {
        let (_, root) = Node::parse_document(text)?;
        Method::from_node(&root)
    }

    /// Build a method from its object tree.
    pub fn from_node(root: &Node) -> Result<Method> {
        let Node::Complex {
            type_name,
            properties,
        } = root
        else {
            return Err(Error::format(
                "root",
                format!("expected Complex, found {}", root.kind()),
            ));
        };
        let short = type_name.as_deref().and_then(|t| t.split(',').next());
        if short.map(str::trim) != Some(METHOD_TYPE) {
            return Err(Error::format(
                "root",
                format!(
                    "not a method: type is {:?}",
                    type_name.as_deref().unwrap_or("missing")
                ),
            ));
        }

        let mut props = Props::new(properties);
        let steps = props
            .take("Steps")
            .map(|n| {
                n.items()
                    .iter()
                    .enumerate()
                    .map(|(i, s)| Step::from_node(s).map_err(|e| at_step(e, i)))
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?
            .unwrap_or_default();
        let worktable_resource_maps = props
            .take("WorktableResourceMaps")
            .map(|n| n.items().to_vec())
            .unwrap_or_default();

        let email = props.has("SMTPServer").then(|| EmailSettings {
            send: props.bool("SendEmailNotification"),
            use_global_settings: props.bool("UseGlobalEmailSettings"),
            sender: props.text("Sender"),
            smtp_server: props.text("SMTPServer"),
            smtp_port: props.int("SMTPPort"),
            smtp_user: props.text("SMTPUser"),
            smtp_password: Secret(props.text("SMTPPassword")),
            smtp_enable_ssl: props.bool("SMTPEnableSsl"),
            recipients: props.text("Recipients"),
            in_test_mode: props.bool("NotificationInTestMode"),
            on_start: props.bool("NotificationStart"),
            on_pause_or_error: props.bool("NotificationPauseOrError"),
            on_finish: props.bool("NotificationFinish"),
        });

        Ok(Method {
            name: props.text("Name"),
            description: props.text("Description"),
            steps,
            worktable_resource_maps,
            sub_method_only: props.bool("SubMethodOnly"),
            user_permission: props.bool("UserPermission"),
            plate_index: props.int("PlateIndex"),
            plate_name: props.text("PlateName"),
            schedule_id: props.text("ScheduleID"),
            uses_links: props.opt_bool("UsesLinks"),
            has_complete_worktable: props.opt_bool("HasCompleteWT"),
            email,
            other: props.rest(),
        })
    }
}

impl Step {
    fn from_node(node: &Node) -> Result<Step> {
        let Node::Complex { properties, .. } = node else {
            return Err(Error::format(
                "step",
                format!("expected Complex, found {}", node.kind()),
            ));
        };
        let mut props = Props::new(properties);
        let parameters = match props.take("Parameters") {
            None => Vec::new(),
            Some(dict @ Node::Dictionary { .. }) => dict
                .entries()
                .iter()
                .map(|(k, v)| {
                    let key = k
                        .value()
                        .and_then(Value::as_text)
                        .ok_or_else(|| Error::format("parameter", "key is not text"))?;
                    let value = match v {
                        Node::Null => None,
                        Node::Simple { value, .. } => Some(value.clone()),
                        other => {
                            return Err(Error::format(
                                format!("parameter {key}"),
                                format!("value is a {}, expected Simple or Null", other.kind()),
                            ))
                        }
                    };
                    Ok(Parameter {
                        key: key.to_owned(),
                        value,
                    })
                })
                .collect::<Result<_>>()?,
            Some(other) => {
                return Err(Error::format(
                    "Parameters",
                    format!("expected Dictionary, found {}", other.kind()),
                ))
            }
        };
        let command_name = props.text("CommandName");
        if command_name.is_empty() {
            return Err(Error::format("step", "has no CommandName"));
        }
        Ok(Step {
            device_id: props.text("DeviceId"),
            command_id: props.text("CommandId"),
            command_name,
            enabled: props.opt_bool("Enabled").unwrap_or(true),
            estimate_time: props.f64("EstimateTime"),
            parameters,
            other: props.rest(),
        })
    }
}

fn at_step(e: Error, index: usize) -> Error {
    match e {
        Error::Format { at, message } => Error::Format {
            at: format!("step {} {at}", index + 1),
            message,
        },
        other => other,
    }
}

/// Reads named properties once each and keeps the ones nobody asked for.
struct Props<'a> {
    remaining: Vec<&'a Property>,
}

impl<'a> Props<'a> {
    fn new(properties: &'a [Property]) -> Self {
        Props {
            remaining: properties.iter().collect(),
        }
    }

    fn has(&self, name: &str) -> bool {
        self.remaining.iter().any(|p| p.name == name)
    }

    fn take(&mut self, name: &str) -> Option<&'a Node> {
        let i = self.remaining.iter().position(|p| p.name == name)?;
        Some(&self.remaining.remove(i).node)
    }

    fn value(&mut self, name: &str) -> Option<&'a Value> {
        self.take(name).and_then(Node::value)
    }

    fn text(&mut self, name: &str) -> String {
        self.value(name)
            .and_then(Value::as_text)
            .unwrap_or_default()
            .to_owned()
    }

    fn opt_bool(&mut self, name: &str) -> Option<bool> {
        self.value(name).and_then(Value::as_bool)
    }

    fn bool(&mut self, name: &str) -> bool {
        self.opt_bool(name).unwrap_or(false)
    }

    fn f64(&mut self, name: &str) -> Option<f64> {
        self.value(name).and_then(Value::as_f64)
    }

    fn int(&mut self, name: &str) -> Option<i64> {
        self.value(name)
            .and_then(Value::as_text)
            .and_then(|s| s.trim().parse().ok())
    }

    fn rest(self) -> Vec<Property> {
        self.remaining.into_iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A two-step method in the layout MM4 writes (a hand-made example).
    const METHOD: &str = r#"<Complex name="Root" type="MethodManager.Data.Dto.MethodDto, MethodManager.Data"><Properties>
      <Simple name="Name" value="" />
      <Collection name="Steps"><Properties><Simple name="Capacity" value="2" /></Properties><Items>
        <Complex><Properties>
          <Simple name="DeviceId" value="CB6C17C3-FFBF-49F3-870F-83748F24A4AD" />
          <Simple name="CommandId" value="e9dd8d6b-c4c8-1212-5999-7a550896d960" />
          <Simple name="CommandName" value="Temperature (thetaTemp-1)" />
          <Simple name="Enabled" value="True" />
          <Simple name="EstimateTime" value="0" />
          <Dictionary name="Parameters"><Items>
            <Item><Simple value="_setpointC" /><Simple type="System.Double, mscorlib" value="35.0" /></Item>
            <Item><Simple value="GotoLabel" /><Null /></Item>
          </Items></Dictionary>
        </Properties></Complex>
        <Complex><Properties>
          <Simple name="DeviceId" value="05fb9ae8-0bef-44ae-939d-9bcda4238c84" />
          <Simple name="CommandId" value="22cc8f57-0eb6-b21e-f444-459987342bfb" />
          <Simple name="CommandName" value="End If" />
          <Simple name="Enabled" value="False" />
          <Dictionary name="Parameters"><Items /></Dictionary>
        </Properties></Complex>
      </Items></Collection>
      <Collection name="WorktableResourceMaps"><Properties><Simple name="Capacity" value="0" /></Properties><Items /></Collection>
      <Simple name="SubMethodOnly" value="True" />
      <Simple name="Description" value="Heat and hold." />
      <Simple name="PlateIndex" value="-1" />
      <Simple name="SMTPServer" value="mail.example.com" />
      <Simple name="SMTPPort" value="587" />
      <Simple name="SMTPPassword" value="hunter2" />
      <Simple name="FutureSetting" value="x" />
    </Properties></Complex>"#;

    #[test]
    fn reads_a_method() -> Result<()> {
        let m = Method::parse(METHOD)?;
        assert_eq!(m.description, "Heat and hold.");
        assert!(m.sub_method_only);
        assert_eq!(m.plate_index, Some(-1));
        assert_eq!(m.steps.len(), 2);

        let heat = &m.steps[0];
        assert_eq!(heat.command(), "Temperature");
        assert_eq!(heat.device_label(), Some("thetaTemp-1"));
        assert!(heat.enabled);
        assert_eq!(heat.estimate_time, Some(0.0));
        assert_eq!(heat.parameter("_setpointC"), Some(&Value::Double(35.0)));
        assert_eq!(heat.parameters[1].value, None);

        let end = &m.steps[1];
        assert_eq!(end.command(), "End If");
        assert_eq!(end.device_label(), None);
        assert!(!end.enabled);

        let email = m
            .email
            .as_ref()
            .map(|e| (e.smtp_port, e.smtp_password.expose()));
        assert_eq!(email, Some((Some(587), "hunter2")));
        assert_eq!(m.other.len(), 1);
        assert_eq!(m.other[0].name, "FutureSetting");
        Ok(())
    }

    #[test]
    fn never_shows_the_password() -> Result<()> {
        let m = Method::parse(METHOD)?;
        assert!(!format!("{m:?}").contains("hunter2"));
        let json = serde_json::to_string(&m).unwrap_or_default();
        assert!(json.contains("<redacted>") && !json.contains("hunter2"));
        Ok(())
    }

    #[test]
    fn splits_command_names() {
        assert_eq!(
            split_command_name("Aspirate(VVP96)"),
            ("Aspirate", Some("VVP96"))
        );
        assert_eq!(
            split_command_name("Method Shake On(BioShake_Q1)"),
            ("Method Shake On", Some("BioShake_Q1"))
        );
        assert_eq!(split_command_name("If"), ("If", None));
        assert_eq!(split_command_name("()"), ("()", None));
        assert_eq!(split_command_name("Note (x"), ("Note (x", None));
    }

    #[test]
    fn rejects_files_that_are_not_methods() {
        assert!(
            Method::parse(r#"<Complex type="Other.Thing, X"><Properties/></Complex>"#).is_err()
        );
        assert!(Method::parse(r#"<Simple value="1"/>"#).is_err());
    }
}
