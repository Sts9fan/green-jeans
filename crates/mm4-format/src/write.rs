//! Writing methods back to `.met` files, in the layout MM4 writes: UTF-8 with
//! a byte-order mark, CRLF line ends, two-space indents.

use crate::method::{EmailSettings, Method, Step};
use crate::object::{Node, Property};
use crate::value::Value;

/// The root type MM4 writes for methods.
pub const METHOD_TYPE_FULL: &str = "MethodManager.Data.Dto.MethodDto, MethodManager.Data";

struct Xml {
    out: String,
    depth: usize,
}

impl Xml {
    fn line(&mut self, text: &str) {
        for _ in 0..self.depth {
            self.out.push_str("  ");
        }
        self.out.push_str(text);
        self.out.push_str("\r\n");
    }

    fn open(&mut self, text: &str) {
        self.line(text);
        self.depth += 1;
    }

    fn close(&mut self, text: &str) {
        self.depth = self.depth.saturating_sub(1);
        self.line(text);
    }

    /// `<Simple name? type? value />`.
    fn simple(&mut self, name: Option<&str>, type_name: Option<&str>, value: &str) {
        let mut t = String::from("<Simple");
        if let Some(n) = name {
            t.push_str(&format!(" name=\"{}\"", escape(n)));
        }
        if let Some(ty) = type_name {
            t.push_str(&format!(" type=\"{}\"", escape(ty)));
        }
        t.push_str(&format!(" value=\"{}\" />", escape(value)));
        self.line(&t);
    }

    fn start(&mut self, tag: &str, name: Option<&str>, type_name: Option<&str>) {
        let mut t = format!("<{tag}");
        if let Some(n) = name {
            t.push_str(&format!(" name=\"{}\"", escape(n)));
        }
        if let Some(ty) = type_name {
            t.push_str(&format!(" type=\"{}\"", escape(ty)));
        }
        t.push('>');
        self.open(&t);
    }

    fn properties(&mut self, props: &[Property]) {
        if props.is_empty() {
            return;
        }
        self.open("<Properties>");
        for p in props {
            self.node(Some(&p.name), &p.node);
        }
        self.close("</Properties>");
    }

    fn node(&mut self, name: Option<&str>, node: &Node) {
        match node {
            Node::Null => match name {
                Some(n) => self.line(&format!("<Null name=\"{}\" />", escape(n))),
                None => self.line("<Null />"),
            },
            Node::Simple { type_name, value } => {
                self.simple(name, type_name.as_deref(), &value.raw());
            }
            Node::Complex {
                type_name,
                properties,
            } => {
                self.start("Complex", name, type_name.as_deref());
                self.properties(properties);
                self.close("</Complex>");
            }
            Node::Collection {
                type_name,
                properties,
                items,
            } => {
                self.start("Collection", name, type_name.as_deref());
                self.properties(properties);
                self.items(items.iter().map(|n| (None, n)));
                self.close("</Collection>");
            }
            Node::Dictionary {
                type_name,
                properties,
                entries,
            } => {
                self.start("Dictionary", name, type_name.as_deref());
                self.properties(properties);
                if entries.is_empty() {
                    self.line("<Items />");
                } else {
                    self.open("<Items>");
                    for (k, v) in entries {
                        self.open("<Item>");
                        self.node(None, k);
                        self.node(None, v);
                        self.close("</Item>");
                    }
                    self.close("</Items>");
                }
                self.close("</Dictionary>");
            }
        }
    }

    fn items<'n>(&mut self, items: impl ExactSizeIterator<Item = (Option<&'n str>, &'n Node)>) {
        if items.len() == 0 {
            self.line("<Items />");
            return;
        }
        self.open("<Items>");
        for (name, n) in items {
            self.node(name, n);
        }
        self.close("</Items>");
    }

    /// A list property with its `Capacity`, as MM4 writes lists.
    fn list<'n>(
        &mut self,
        name: &str,
        type_name: Option<&str>,
        items: impl ExactSizeIterator<Item = &'n Node>,
    ) {
        self.start("Collection", Some(name), type_name);
        self.open("<Properties>");
        self.simple(Some("Capacity"), None, &items.len().to_string());
        self.close("</Properties>");
        self.items(items.map(|n| (None, n)));
        self.close("</Collection>");
    }
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            '\t' => out.push_str("&#x9;"),
            c => out.push(c),
        }
    }
    out
}

fn bool_text(b: bool) -> &'static str {
    if b {
        "True"
    } else {
        "False"
    }
}

fn step_node(step: &Step) -> Node {
    let simple = |name: &str, value: String| Property {
        name: name.to_owned(),
        node: Node::Simple {
            type_name: None,
            value: Value::Text(value),
        },
    };
    let mut props = vec![
        simple("DeviceId", step.device_id.clone()),
        simple("CommandId", step.command_id.clone()),
        simple("CommandName", step.command_name.clone()),
        simple("Enabled", bool_text(step.enabled).to_owned()),
    ];
    if let Some(t) = step.estimate_time {
        props.push(simple("EstimateTime", Value::Double(t).raw()));
    }
    let entries = step
        .parameters
        .iter()
        .map(|p| {
            let key = Node::Simple {
                type_name: None,
                value: Value::Text(p.key.clone()),
            };
            let value = match &p.value {
                None => Node::Null,
                Some(v) => Node::Simple {
                    type_name: Some(v.type_name().to_owned()),
                    value: v.clone(),
                },
            };
            (key, value)
        })
        .collect();
    props.push(Property {
        name: "Parameters".into(),
        node: Node::Dictionary {
            type_name: None,
            properties: Vec::new(),
            entries,
        },
    });
    props.extend(step.other.iter().cloned());
    Node::Complex {
        type_name: None,
        properties: props,
    }
}

fn email_props(e: &EmailSettings, out: &mut Xml) {
    let b = |v: bool| bool_text(v).to_owned();
    for (name, value) in [
        ("SendEmailNotification", b(e.send)),
        ("UseGlobalEmailSettings", b(e.use_global_settings)),
        ("Sender", e.sender.clone()),
        ("SMTPServer", e.smtp_server.clone()),
        (
            "SMTPPort",
            e.smtp_port.map(|p| p.to_string()).unwrap_or_default(),
        ),
        ("SMTPUser", e.smtp_user.clone()),
        ("SMTPPassword", e.smtp_password.expose().to_owned()),
        ("SMTPEnableSsl", b(e.smtp_enable_ssl)),
        ("NotificationInTestMode", b(e.in_test_mode)),
        ("NotificationStart", b(e.on_start)),
        ("NotificationPauseOrError", b(e.on_pause_or_error)),
        ("NotificationFinish", b(e.on_finish)),
        ("Recipients", e.recipients.clone()),
    ] {
        out.simple(Some(name), None, &value);
    }
}

impl Method {
    /// The method as `.met` text (without the byte-order mark; see [`Method::to_bytes`]).
    pub fn to_xml(&self) -> String {
        let mut x = Xml {
            out: String::new(),
            depth: 0,
        };
        x.start("Complex", Some("Root"), Some(METHOD_TYPE_FULL));
        x.open("<Properties>");
        x.simple(Some("Name"), None, &self.name);
        let steps: Vec<Node> = self.steps.iter().map(step_node).collect();
        x.list("Steps", None, steps.iter());
        x.list(
            "WorktableResourceMaps",
            None,
            self.worktable_resource_maps.iter(),
        );
        x.simple(
            Some("UserPermission"),
            None,
            bool_text(self.user_permission),
        );
        x.simple(Some("SubMethodOnly"), None, bool_text(self.sub_method_only));
        x.simple(Some("Description"), None, &self.description);
        x.simple(
            Some("PlateIndex"),
            None,
            &self.plate_index.map(|i| i.to_string()).unwrap_or_default(),
        );
        x.simple(Some("PlateName"), None, &self.plate_name);
        x.simple(Some("ScheduleID"), None, &self.schedule_id);
        if let Some(e) = &self.email {
            email_props(e, &mut x);
        }
        if let Some(v) = self.uses_links {
            x.simple(Some("UsesLinks"), None, bool_text(v));
        }
        if let Some(v) = self.has_complete_worktable {
            x.simple(Some("HasCompleteWT"), None, bool_text(v));
        }
        for p in &self.other {
            x.node(Some(&p.name), &p.node);
        }
        x.close("</Properties>");
        x.close("</Complex>");
        x.out
    }

    /// Write the method to `target`, checking first that what's written
    /// reads back the same. A file already there is kept as `.met.bak`.
    pub fn save(&self, target: &std::path::Path) -> std::result::Result<(), String> {
        let bytes = self.to_bytes();
        let text = crate::text::decode(&bytes).map_err(|e| e.to_string())?;
        let back = Method::parse(&text).map_err(|e| e.to_string())?;
        if &back != self {
            return Err("the written method doesn't read back the same; not saved".into());
        }
        if target.exists() {
            std::fs::copy(target, target.with_extension("met.bak"))
                .map_err(|e| format!("backing up: {e}"))?;
        }
        std::fs::write(target, bytes).map_err(|e| e.to_string())
    }

    /// The bytes of a `.met` file: UTF-8 with a byte-order mark.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(self.to_xml().as_bytes());
        bytes
    }
}

#[cfg(test)]
mod tests {
    use crate::method::Parameter;
    use crate::Method;

    #[test]
    fn writes_what_it_reads() -> crate::Result<()> {
        let xml = r#"<Complex name="Root" type="MethodManager.Data.Dto.MethodDto, MethodManager.Data"><Properties>
          <Simple name="Name" value="" />
          <Collection name="Steps"><Properties><Simple name="Capacity" value="1" /></Properties><Items>
            <Complex><Properties>
              <Simple name="DeviceId" value="05fb9ae8-0bef-44ae-939d-9bcda4238c84" />
              <Simple name="CommandId" value="e9dd8d6b-c4c8-1212-5999-7a550896d960" />
              <Simple name="CommandName" value="Show Message" />
              <Simple name="Enabled" value="True" />
              <Dictionary name="Parameters"><Items>
                <Item><Simple value="Message" /><Simple type="System.String, mscorlib" value="Tips &amp; &quot;plates&quot;&#xA;line 2" /></Item>
                <Item><Simple value="AutoCloseTime" /><Simple type="System.Int32, mscorlib" value="8" /></Item>
                <Item><Simple value="GotoLabel" /><Null /></Item>
              </Items></Dictionary>
            </Properties></Complex>
          </Items></Collection>
          <Collection name="WorktableResourceMaps"><Properties><Simple name="Capacity" value="0" /></Properties><Items /></Collection>
          <Simple name="Description" value="d" />
        </Properties></Complex>"#;
        let m = Method::parse(xml)?;
        let again = Method::parse(&m.to_xml())?;
        assert_eq!(again, m);
        assert_eq!(
            again.steps[0].parameters[0],
            Parameter {
                key: "Message".into(),
                value: Some(crate::Value::Text("Tips & \"plates\"\nline 2".into()))
            }
        );
        assert!(m
            .to_xml()
            .contains("type=\"System.Int32, mscorlib\" value=\"8\""));
        assert!(m.to_bytes().starts_with(&[0xEF, 0xBB, 0xBF]));
        Ok(())
    }
}
