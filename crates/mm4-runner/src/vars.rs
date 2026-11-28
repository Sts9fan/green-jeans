//! Method variables and `#name#` substitution.

use crate::error::{RunError, RunResult};
use std::collections::BTreeMap;

/// Longest text a variable may hold, so a runaway loop can't eat memory.
pub const MAX_VALUE_LEN: usize = 1 << 20;

/// Variables are text, as in MM4; arithmetic parses them when needed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Variables {
    values: BTreeMap<String, String>,
}

impl Variables {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    /// The value, or an error naming the missing variable.
    pub fn require(&self, name: &str) -> RunResult<&str> {
        self.get(name)
            .ok_or_else(|| RunError::UnknownVariable(name.to_owned()))
    }

    pub fn set(&mut self, name: &str, value: impl Into<String>) -> RunResult<()> {
        let value = value.into();
        if value.len() > MAX_VALUE_LEN {
            return Err(RunError::Invalid(format!(
                "value for {name} is longer than {MAX_VALUE_LEN} bytes"
            )));
        }
        self.values.insert(name.to_owned(), value);
        Ok(())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.values.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// What a step's variable field gives: the variable's value when it
    /// names one, otherwise the field read as an expression over variables
    /// (`Col_Sample + 1`, `max(Height, 10)`, `#Rows# * 8`), as a number.
    pub fn value_of(&self, reference: &str) -> RunResult<String> {
        if let Some(v) = self.get(reference) {
            return Ok(v.to_owned());
        }
        let text = self.substitute(reference)?;
        if let Some(v) = self.get(text.trim()) {
            return Ok(v.to_owned());
        }
        let lookup = |name: &str| self.get(name).and_then(parse_number);
        match crate::expr::evaluate_with(&text, &lookup) {
            Ok(n) => Ok(format_number(n)),
            // A plain name that isn't set: say so, as before.
            Err(_) if is_name(reference) => self.require(reference).map(str::to_owned),
            Err(e) => Err(e),
        }
    }

    /// Replace `#name#` and `#name,FORMAT#` with variable values.
    ///
    /// A `#` that doesn't start a well-formed reference is kept as written, so
    /// text such as `Plate #1` passes through. A well-formed reference to a
    /// missing variable is an error.
    pub fn substitute(&self, text: &str) -> RunResult<String> {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find('#') {
            out.push_str(&rest[..start]);
            let after = &rest[start + 1..];
            match after.find('#').map(|end| (&after[..end], end)) {
                Some((inner, end)) if is_reference(inner) => {
                    let (name, format) = match inner.split_once(',') {
                        Some((n, f)) => (n, Some(f)),
                        None => (inner, None),
                    };
                    let value = self.require(name)?;
                    match format {
                        Some(f) => out.push_str(&apply_format(value, f)?),
                        None => out.push_str(value),
                    }
                    rest = &after[end + 1..];
                }
                _ => {
                    out.push('#');
                    rest = after;
                }
            }
            if out.len() > MAX_VALUE_LEN {
                return Err(RunError::Invalid("substituted text is too long".into()));
            }
        }
        out.push_str(rest);
        Ok(out)
    }
}

fn is_name(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_reference(inner: &str) -> bool {
    match inner.split_once(',') {
        Some((name, format)) => is_name(name) && !format.is_empty(),
        None => is_name(inner),
    }
}

/// .NET-style numeric formats: `D<n>` (whole number, at least n digits) and
/// `F<n>` (n decimals).
fn apply_format(value: &str, format: &str) -> RunResult<String> {
    let bad = || RunError::Invalid(format!("cannot format {value:?} as {format}"));
    let (kind, digits) = format.split_at(1.min(format.len()));
    let digits: usize = if digits.is_empty() {
        0
    } else {
        digits.parse().map_err(|_| bad())?
    };
    if digits > 64 {
        return Err(bad());
    }
    let n = parse_number(value).ok_or_else(bad)?;
    match kind {
        "D" | "d" => {
            if n.fract() != 0.0 || n.abs() > 9.0e15 {
                return Err(bad());
            }
            // Whole and in range, checked above.
            #[allow(clippy::cast_possible_truncation)]
            let whole = n as i64;
            let sign = if whole < 0 { "-" } else { "" };
            Ok(format!("{sign}{:0digits$}", whole.unsigned_abs()))
        }
        "F" | "f" => Ok(format!("{n:.digits$}")),
        _ => Err(RunError::NotSupported(format!("number format {format}"))),
    }
}

/// Parse a number the way MM4 writes them (invariant culture).
pub fn parse_number(text: &str) -> Option<f64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    t.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// Write a number as MM4 would show it: .NET Framework prints doubles to 15
/// significant digits (so 113 * 1.13 shows as 127.69), and whole numbers
/// without decimals.
pub fn format_number(n: f64) -> String {
    let n = format!("{n:.14e}").parse::<f64>().unwrap_or(n);
    if n.fract() == 0.0 && n.abs() < 9.0e15 {
        format!("{n:.0}")
    } else {
        format!("{n}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> Variables {
        let mut v = Variables::default();
        for (k, val) in pairs {
            let _ = v.set(k, *val);
        }
        v
    }

    #[test]
    fn substitutes_references() -> RunResult<()> {
        let v = vars(&[("tipCount", "7"), ("loopCounter", "3")]);
        assert_eq!(v.substitute("300NF_#tipCount,D2#")?, "300NF_07");
        assert_eq!(v.substitute("Sample_0#loopCounter#")?, "Sample_03");
        assert_eq!(v.substitute("Plate #1 and # sign")?, "Plate #1 and # sign");
        assert_eq!(v.substitute("#loopCounter##tipCount#")?, "37");
        assert!(matches!(
            v.substitute("#missing#"),
            Err(RunError::UnknownVariable(_))
        ));
        Ok(())
    }

    #[test]
    fn formats_numbers() -> RunResult<()> {
        assert_eq!(apply_format("7", "D2")?, "07");
        assert_eq!(apply_format("-7", "D3")?, "-007");
        assert_eq!(apply_format("1.5", "F2")?, "1.50");
        assert!(apply_format("1.5", "D2").is_err());
        assert!(apply_format("x", "D2").is_err());
        assert_eq!(format_number(4.0), "4");
        assert_eq!(format_number(113.0 * 1.13), "127.69");
        Ok(())
    }
}
