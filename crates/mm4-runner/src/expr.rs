//! Arithmetic for the Expression command and for every place a step names a
//! variable: numbers, `+ - * / %`, `^` (power), parentheses, unary minus,
//! variable names (`Col_Sample + 1`), and the functions `min`, `max`,
//! `round`, `floor`, `ceil`, `abs` and `sqrt`; `#var#` is substituted first.

use crate::error::{RunError, RunResult};
use crate::vars::parse_number;

/// Longest expression accepted.
pub const MAX_LEN: usize = 4096;
/// Deepest parenthesis nesting accepted.
pub const MAX_DEPTH: usize = 64;

/// Evaluate an expression that has already had its variables substituted.
pub fn evaluate(text: &str) -> RunResult<f64> {
    evaluate_with(text, &|_| None)
}

/// Evaluate, looking up names with `lookup` (a variable's number).
pub fn evaluate_with(text: &str, lookup: &dyn Fn(&str) -> Option<f64>) -> RunResult<f64> {
    if text.len() > MAX_LEN {
        return Err(invalid(text, "too long"));
    }
    let mut p = Parser {
        text,
        bytes: text.as_bytes(),
        pos: 0,
        depth: 0,
        lookup,
    };
    let value = p.sum()?;
    p.skip_space();
    if p.pos != p.bytes.len() {
        return Err(invalid(text, "unexpected text"));
    }
    if !value.is_finite() {
        return Err(invalid(text, "result is not a finite number"));
    }
    Ok(value)
}

fn invalid(text: &str, why: &str) -> RunError {
    RunError::Invalid(format!("expression {text:?}: {why}"))
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
    lookup: &'a dyn Fn(&str) -> Option<f64>,
}

impl Parser<'_> {
    fn skip_space(&mut self) {
        while self
            .bytes
            .get(self.pos)
            .is_some_and(u8::is_ascii_whitespace)
        {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_space();
        self.bytes.get(self.pos).copied()
    }

    fn sum(&mut self) -> RunResult<f64> {
        let mut value = self.product()?;
        while let Some(op @ (b'+' | b'-')) = self.peek() {
            self.pos += 1;
            let rhs = self.product()?;
            value = if op == b'+' { value + rhs } else { value - rhs };
        }
        Ok(value)
    }

    fn product(&mut self) -> RunResult<f64> {
        let mut value = self.unary()?;
        while let Some(op @ (b'*' | b'/' | b'%')) = self.peek() {
            self.pos += 1;
            let rhs = self.unary()?;
            if op != b'*' && rhs == 0.0 {
                return Err(invalid(self.text, "division by zero"));
            }
            value = match op {
                b'*' => value * rhs,
                b'/' => value / rhs,
                _ => value % rhs,
            };
        }
        Ok(value)
    }

    fn unary(&mut self) -> RunResult<f64> {
        match self.peek() {
            Some(b'-') => {
                self.pos += 1;
                self.nested(|p| p.unary()).map(|v| -v)
            }
            Some(b'+') => {
                self.pos += 1;
                self.nested(|p| p.unary())
            }
            _ => self.power(),
        }
    }

    /// `a ^ b`, binding tighter than unary minus on the left (`-2^2` = -4)
    /// and right to left (`2^3^2` = 2^9).
    fn power(&mut self) -> RunResult<f64> {
        let base = self.atom()?;
        if self.peek() == Some(b'^') {
            self.pos += 1;
            let exp = self.nested(|p| p.unary())?;
            let v = base.powf(exp);
            if !v.is_finite() {
                return Err(invalid(self.text, "power out of range"));
            }
            return Ok(v);
        }
        Ok(base)
    }

    fn nested(&mut self, f: impl FnOnce(&mut Self) -> RunResult<f64>) -> RunResult<f64> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(invalid(self.text, "nested too deeply"));
        }
        let v = f(self);
        self.depth -= 1;
        v
    }

    fn atom(&mut self) -> RunResult<f64> {
        match self.peek() {
            Some(b'(') => {
                self.pos += 1;
                let v = self.nested(|p| p.sum())?;
                if self.peek() != Some(b')') {
                    return Err(invalid(self.text, "missing )"));
                }
                self.pos += 1;
                Ok(v)
            }
            Some(c) if c.is_ascii_digit() || c == b'.' => {
                let start = self.pos;
                while self
                    .bytes
                    .get(self.pos)
                    .is_some_and(|c| c.is_ascii_digit() || *c == b'.')
                {
                    self.pos += 1;
                }
                // Exponent, as .NET may write 1E-05.
                if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
                    let save = self.pos;
                    self.pos += 1;
                    if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                        self.pos += 1;
                    }
                    if self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                        while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                            self.pos += 1;
                        }
                    } else {
                        self.pos = save;
                    }
                }
                let s = self.text.get(start..self.pos).unwrap_or_default();
                parse_number(s).ok_or_else(|| invalid(self.text, "bad number"))
            }
            Some(c) if c.is_ascii_alphabetic() || c == b'_' => {
                let start = self.pos;
                while self
                    .bytes
                    .get(self.pos)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'.')
                {
                    self.pos += 1;
                }
                let name = self
                    .text
                    .get(start..self.pos)
                    .unwrap_or_default()
                    .to_owned();
                if self.peek() == Some(b'(') {
                    self.pos += 1;
                    let mut args = Vec::new();
                    if self.peek() != Some(b')') {
                        loop {
                            args.push(self.nested(|p| p.sum())?);
                            match self.peek() {
                                Some(b',') => self.pos += 1,
                                _ => break,
                            }
                        }
                    }
                    if self.peek() != Some(b')') {
                        return Err(invalid(
                            self.text,
                            "missing ) after the function's arguments",
                        ));
                    }
                    self.pos += 1;
                    return self.call(&name, &args);
                }
                (self.lookup)(&name).ok_or_else(|| {
                    invalid(
                        self.text,
                        &format!("{name} is not a variable holding a number"),
                    )
                })
            }
            _ => Err(invalid(self.text, "expected a number")),
        }
    }

    fn call(&self, name: &str, args: &[f64]) -> RunResult<f64> {
        let one = || match args {
            [x] => Ok(*x),
            _ => Err(invalid(self.text, &format!("{name}() takes one number"))),
        };
        Ok(match name.to_ascii_lowercase().as_str() {
            "min" | "max" if args.is_empty() => {
                return Err(invalid(self.text, &format!("{name}() needs numbers")))
            }
            "min" => args.iter().copied().fold(f64::INFINITY, f64::min),
            "max" => args.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            "round" => match args {
                [x] => x.round(),
                [x, d] if (0.0..=15.0).contains(d) => {
                    let f = 10f64.powi(d.round() as i32);
                    (x * f).round() / f
                }
                _ => return Err(invalid(self.text, "round(x) or round(x, digits 0-15)")),
            },
            "floor" => one()?.floor(),
            "ceil" => one()?.ceil(),
            "abs" => one()?.abs(),
            "sqrt" => {
                let x = one()?;
                if x < 0.0 {
                    return Err(invalid(self.text, "sqrt of a negative number"));
                }
                x.sqrt()
            }
            _ => return Err(invalid(self.text, &format!("unknown function {name}()"))),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_arithmetic() -> RunResult<()> {
        assert_eq!(evaluate("1")?, 1.0);
        assert_eq!(evaluate("-7")?, -7.0);
        assert_eq!(evaluate("12-3")?, 9.0);
        assert_eq!(evaluate("(4*8.5)+15")?, 49.0);
        assert_eq!(evaluate("2+3*4")?, 14.0);
        assert_eq!(evaluate(" 10 / 4 ")?, 2.5);
        assert_eq!(evaluate("2--1")?, 3.0);
        assert_eq!(evaluate("1E-05*2")?, 2e-5);
        Ok(())
    }

    #[test]
    fn variables_functions_and_more_operators() -> RunResult<()> {
        let vars = |n: &str| match n {
            "Col_Sample" => Some(3.0),
            "Height" => Some(70.0),
            _ => None,
        };
        let e = |t: &str| evaluate_with(t, &vars);
        assert_eq!(e("Col_Sample + 1")?, 4.0);
        assert_eq!(e("Height*2 - Col_Sample")?, 137.0);
        assert_eq!(e("10 % 4")?, 2.0);
        assert_eq!(e("2^3^2")?, 512.0);
        assert_eq!(e("-2^2")?, -4.0);
        assert_eq!(e("max(Col_Sample, 5, 1)")?, 5.0);
        assert_eq!(e("min(Height, 9)")?, 9.0);
        assert_eq!(e("round(2.345, 2)")?, 2.35);
        assert_eq!(e("floor(Height / 9)")?, 7.0);
        assert_eq!(e("ceil(0.1) + abs(-2) + sqrt(16)")?, 7.0);
        for bad in [
            "Nope + 1",
            "sqrt(-1)",
            "foo(1)",
            "max()",
            "round(1,2,3)",
            "10 % 0",
        ] {
            assert!(e(bad).is_err(), "{bad}");
        }
        Ok(())
    }

    #[test]
    fn rejects_bad_expressions() {
        for bad in ["", "1+", "(1", "1)", "x", "1/0", "1..2", "#v#"] {
            assert!(evaluate(bad).is_err(), "{bad}");
        }
        assert!(evaluate(&"(".repeat(MAX_DEPTH + 1)).is_err());
        assert!(evaluate(&"-".repeat(10_000)).is_err());
    }
}
