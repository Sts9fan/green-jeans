//! The generic object tree inside `.met` files.
//!
//! Methods are stored as a tree of five element kinds, worked out from the
//! files themselves:
//!
//! - `<Simple name? type? value>`: one value. `type` is a .NET type name such as
//!   `System.Double, mscorlib`; without it the value is text.
//! - `<Complex name? type?><Properties>…</Properties></Complex>`: an object whose
//!   properties are named child elements.
//! - `<Collection name? type?><Properties>…</Properties><Items>…</Items></Collection>`:
//!   a list (its properties hold the list's `Capacity`).
//! - `<Dictionary name? type?><Properties>…</Properties><Items><Item>key value</Item>…</Items></Dictionary>`.
//! - `<Null name?/>`: no value.

use crate::error::{Error, Result};
use crate::value::Value;
use serde::Serialize;

/// Deepest nesting accepted; real methods use about 12 levels.
pub const MAX_DEPTH: usize = 128;

/// One node of the object tree.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Node {
    Null,
    Simple {
        /// The `type` attribute as written, so writing the node back keeps it.
        #[serde(skip_serializing_if = "Option::is_none")]
        type_name: Option<String>,
        value: Value,
    },
    Complex {
        #[serde(skip_serializing_if = "Option::is_none")]
        type_name: Option<String>,
        properties: Vec<Property>,
    },
    Collection {
        #[serde(skip_serializing_if = "Option::is_none")]
        type_name: Option<String>,
        properties: Vec<Property>,
        items: Vec<Node>,
    },
    Dictionary {
        #[serde(skip_serializing_if = "Option::is_none")]
        type_name: Option<String>,
        properties: Vec<Property>,
        entries: Vec<(Node, Node)>,
    },
}

/// A named child of a `Complex`, `Collection` or `Dictionary`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Property {
    pub name: String,
    pub node: Node,
}

impl Node {
    /// Parse a whole `.met` document; returns the root node and its name.
    pub fn parse_document(text: &str) -> Result<(Option<String>, Node)> {
        let doc = roxmltree::Document::parse(text)?;
        let root = doc.root_element();
        let node = parse(root, 0)?;
        Ok((root.attribute("name").map(str::to_owned), node))
    }

    /// Properties of a `Complex`, `Collection` or `Dictionary`; empty otherwise.
    pub fn properties(&self) -> &[Property] {
        match self {
            Node::Complex { properties, .. }
            | Node::Collection { properties, .. }
            | Node::Dictionary { properties, .. } => properties,
            Node::Null | Node::Simple { .. } => &[],
        }
    }

    /// The property with this name, if any.
    pub fn get(&self, name: &str) -> Option<&Node> {
        self.properties()
            .iter()
            .find(|p| p.name == name)
            .map(|p| &p.node)
    }

    /// The value of a `Simple` node.
    pub fn value(&self) -> Option<&Value> {
        match self {
            Node::Simple { value, .. } => Some(value),
            _ => None,
        }
    }

    /// The items of a `Collection`; empty otherwise.
    pub fn items(&self) -> &[Node] {
        match self {
            Node::Collection { items, .. } => items,
            _ => &[],
        }
    }

    /// The entries of a `Dictionary`; empty otherwise.
    pub fn entries(&self) -> &[(Node, Node)] {
        match self {
            Node::Dictionary { entries, .. } => entries,
            _ => &[],
        }
    }

    /// The kind of node, for messages.
    pub fn kind(&self) -> &'static str {
        match self {
            Node::Null => "Null",
            Node::Simple { .. } => "Simple",
            Node::Complex { .. } => "Complex",
            Node::Collection { .. } => "Collection",
            Node::Dictionary { .. } => "Dictionary",
        }
    }
}

fn parse(el: roxmltree::Node<'_, '_>, depth: usize) -> Result<Node> {
    if depth > MAX_DEPTH {
        return Err(Error::format(
            at(el),
            format!("nested more than {MAX_DEPTH} levels"),
        ));
    }
    let type_name = el.attribute("type").map(str::to_owned);
    match el.tag_name().name() {
        "Null" => Ok(Node::Null),
        "Simple" => {
            let raw = el.attribute("value").unwrap_or_default();
            Ok(Node::Simple {
                value: Value::parse(type_name.as_deref(), raw),
                type_name,
            })
        }
        "Complex" => Ok(Node::Complex {
            type_name,
            properties: properties(el, depth)?,
        }),
        "Collection" => {
            let mut items = Vec::new();
            if let Some(list) = child(el, "Items") {
                for item in elements(list) {
                    items.push(parse(item, depth + 1)?);
                }
            }
            Ok(Node::Collection {
                type_name,
                properties: properties(el, depth)?,
                items,
            })
        }
        "Dictionary" => {
            let mut entries = Vec::new();
            if let Some(list) = child(el, "Items") {
                for item in elements(list) {
                    if item.tag_name().name() != "Item" {
                        return Err(Error::format(at(item), "dictionary entry is not <Item>"));
                    }
                    let mut pair = elements(item);
                    let (Some(key), Some(value), None) = (pair.next(), pair.next(), pair.next())
                    else {
                        return Err(Error::format(
                            at(item),
                            "dictionary entry must hold exactly a key and a value",
                        ));
                    };
                    entries.push((parse(key, depth + 1)?, parse(value, depth + 1)?));
                }
            }
            Ok(Node::Dictionary {
                type_name,
                properties: properties(el, depth)?,
                entries,
            })
        }
        other => Err(Error::format(at(el), format!("unknown element <{other}>"))),
    }
}

fn properties(el: roxmltree::Node<'_, '_>, depth: usize) -> Result<Vec<Property>> {
    let Some(props) = child(el, "Properties") else {
        return Ok(Vec::new());
    };
    elements(props)
        .map(|p| {
            let name = p
                .attribute("name")
                .ok_or_else(|| Error::format(at(p), "property has no name"))?;
            Ok(Property {
                name: name.to_owned(),
                node: parse(p, depth + 1)?,
            })
        })
        .collect()
}

fn elements<'a, 'i>(el: roxmltree::Node<'a, 'i>) -> impl Iterator<Item = roxmltree::Node<'a, 'i>> {
    el.children().filter(roxmltree::Node::is_element)
}

fn child<'a, 'i>(el: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
    elements(el).find(|c| c.tag_name().name() == name)
}

/// Where an element is, as `line:column`.
fn at(el: roxmltree::Node<'_, '_>) -> String {
    let pos = el.document().text_pos_at(el.range().start);
    format!("{}:{} <{}>", pos.row, pos.col, el.tag_name().name())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<Complex name="Root" type="A.B, C"><Properties>
        <Simple name="Name" value="x" />
        <Collection name="Steps"><Properties><Simple name="Capacity" value="1" /></Properties>
          <Items><Complex><Properties><Simple name="On" type="System.Boolean, mscorlib" value="True" /></Properties></Complex></Items>
        </Collection>
        <Dictionary name="Parameters"><Items>
          <Item><Simple value="k" /><Simple type="System.Int32, mscorlib" value="7" /></Item>
          <Item><Simple value="n" /><Null /></Item>
        </Items></Dictionary>
      </Properties></Complex>"#;

    #[test]
    fn parses_every_element_kind() -> Result<()> {
        let (name, root) = Node::parse_document(SAMPLE)?;
        assert_eq!(name.as_deref(), Some("Root"));
        assert_eq!(
            root.get("Name").and_then(Node::value),
            Some(&Value::Text("x".into()))
        );
        let steps = root.get("Steps").map(Node::items).unwrap_or_default();
        assert_eq!(steps.len(), 1);
        assert_eq!(
            steps[0].get("On").and_then(Node::value),
            Some(&Value::Bool(true))
        );
        let params = root
            .get("Parameters")
            .map(Node::entries)
            .unwrap_or_default();
        assert_eq!(params.len(), 2);
        assert_eq!(params[0].1.value(), Some(&Value::Int32(7)));
        assert_eq!(params[1].1, Node::Null);
        Ok(())
    }

    #[test]
    fn rejects_bad_structure() {
        for bad in [
            "<Weird/>",
            "<Complex><Properties><Simple value='1'/></Properties></Complex>",
            "<Dictionary><Items><Item><Simple value='k'/></Item></Items></Dictionary>",
            "<Complex",
        ] {
            assert!(Node::parse_document(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn refuses_deep_nesting() {
        let open = "<Collection><Items>".repeat(MAX_DEPTH + 2);
        let close = "</Items></Collection>".repeat(MAX_DEPTH + 2);
        assert!(Node::parse_document(&format!("{open}{close}")).is_err());
    }
}
