//! Typed values of `<Simple>` nodes.

use serde::Serialize;

/// A `<Simple>` value, typed by its `type` attribute.
///
/// A value whose text doesn't parse as its declared type is kept as
/// [`Value::Unparsed`] with the original text, so nothing is lost.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Value {
    /// No `type` attribute, or `System.String`.
    Text(String),
    Bool(bool),
    Byte(u8),
    Int16(i16),
    Int32(i32),
    UInt32(u32),
    Double(f64),
    /// A GUID, kept as written.
    Guid(String),
    /// A type this reader doesn't know yet.
    Other {
        type_name: String,
        raw: String,
    },
    /// A known type whose text didn't parse.
    Unparsed {
        type_name: String,
        raw: String,
    },
}

impl Value {
    /// Build a value from a `type` attribute and the `value` text.
    pub fn parse(type_name: Option<&str>, raw: &str) -> Value {
        let Some(type_name) = type_name else {
            return Value::Text(raw.to_owned());
        };
        // "System.Double, mscorlib" -> "System.Double"
        let short = type_name.split(',').next().unwrap_or(type_name).trim();
        let parsed = match short {
            "System.String" => Some(Value::Text(raw.to_owned())),
            "System.Boolean" => parse_bool(raw).map(Value::Bool),
            "System.Byte" => raw.parse().ok().map(Value::Byte),
            "System.Int16" => raw.parse().ok().map(Value::Int16),
            "System.Int32" => raw.parse().ok().map(Value::Int32),
            "System.UInt32" => raw.parse().ok().map(Value::UInt32),
            "System.Double" => parse_double(raw).map(Value::Double),
            "System.Guid" => is_guid(raw).then(|| Value::Guid(raw.to_owned())),
            _ => {
                return Value::Other {
                    type_name: type_name.to_owned(),
                    raw: raw.to_owned(),
                }
            }
        };
        parsed.unwrap_or_else(|| Value::Unparsed {
            type_name: type_name.to_owned(),
            raw: raw.to_owned(),
        })
    }

    /// The text written in the `value` attribute.
    pub fn raw(&self) -> String {
        match self {
            Value::Text(s) | Value::Guid(s) => s.clone(),
            Value::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
            Value::Byte(n) => n.to_string(),
            Value::Int16(n) => n.to_string(),
            Value::Int32(n) => n.to_string(),
            Value::UInt32(n) => n.to_string(),
            Value::Double(n) => match n {
                n if n.is_nan() => "NaN".to_owned(),
                n if *n == f64::INFINITY => "Infinity".to_owned(),
                n if *n == f64::NEG_INFINITY => "-Infinity".to_owned(),
                n => format!("{n}"),
            },
            Value::Other { raw, .. } | Value::Unparsed { raw, .. } => raw.clone(),
        }
    }

    /// The .NET type to write for this value when it is typed.
    pub fn type_name(&self) -> &str {
        match self {
            Value::Text(_) => "System.String, mscorlib",
            Value::Bool(_) => "System.Boolean, mscorlib",
            Value::Byte(_) => "System.Byte, mscorlib",
            Value::Int16(_) => "System.Int16, mscorlib",
            Value::Int32(_) => "System.Int32, mscorlib",
            Value::UInt32(_) => "System.UInt32, mscorlib",
            Value::Double(_) => "System.Double, mscorlib",
            Value::Guid(_) => "System.Guid, mscorlib",
            Value::Other { type_name, .. } | Value::Unparsed { type_name, .. } => type_name,
        }
    }

    /// The value as text, for values stored as text.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Value::Text(s) | Value::Guid(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            // Untyped properties such as `Enabled` carry "True"/"False" as text.
            Value::Text(s) => parse_bool(s),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Double(v) => Some(*v),
            Value::Byte(v) => Some(f64::from(*v)),
            Value::Int16(v) => Some(f64::from(*v)),
            Value::Int32(v) => Some(f64::from(*v)),
            Value::UInt32(v) => Some(f64::from(*v)),
            Value::Text(s) => parse_double(s),
            _ => None,
        }
    }
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw {
        "True" | "true" => Some(true),
        "False" | "false" => Some(false),
        _ => None,
    }
}

/// .NET writes doubles with an invariant culture: `35.0`, `1E-05`, `NaN`,
/// `Infinity`.
fn parse_double(raw: &str) -> Option<f64> {
    match raw {
        "NaN" => Some(f64::NAN),
        "Infinity" => Some(f64::INFINITY),
        "-Infinity" => Some(f64::NEG_INFINITY),
        _ => raw.parse().ok(),
    }
}

fn is_guid(raw: &str) -> bool {
    let groups: Vec<&str> = raw.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(g, n)| g.len() == n && g.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_values() {
        let t = |ty: &str, raw: &str| Value::parse(Some(ty), raw);
        assert_eq!(Value::parse(None, "VID"), Value::Text("VID".into()));
        assert_eq!(t("System.Double, mscorlib", "35.0"), Value::Double(35.0));
        assert_eq!(t("System.Boolean, mscorlib", "True"), Value::Bool(true));
        assert_eq!(t("System.Byte, mscorlib", "0"), Value::Byte(0));
        assert_eq!(t("System.Int16, mscorlib", "-3"), Value::Int16(-3));
        assert_eq!(t("System.UInt32, mscorlib", "11"), Value::UInt32(11));
        assert_eq!(
            t(
                "System.Guid, mscorlib",
                "e9dd8d6b-c4c8-1212-5999-7a550896d960"
            ),
            Value::Guid("e9dd8d6b-c4c8-1212-5999-7a550896d960".into())
        );
    }

    #[test]
    fn keeps_what_it_cannot_parse() {
        assert_eq!(
            Value::parse(Some("System.Int32, mscorlib"), "lots"),
            Value::Unparsed {
                type_name: "System.Int32, mscorlib".into(),
                raw: "lots".into()
            }
        );
        assert!(matches!(
            Value::parse(Some("Some.Enum, Lib"), "A"),
            Value::Other { .. }
        ));
        assert!(matches!(
            Value::parse(Some("System.Guid, mscorlib"), "nope"),
            Value::Unparsed { .. }
        ));
    }
}
