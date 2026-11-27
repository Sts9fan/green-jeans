//! Arithmetic for the Expression command: numbers, `+ - * /`, parentheses and
//! unary minus, after `#var#` substitution.

use crate::error::{RunError, RunResult};
use crate::vars::parse_number;

/// Longest expression accepted.
pub const MAX_LEN: usize = 4096;
/// Deepest parenthesis nesting accepted.
pub const MAX_DEPTH: usize = 64;

/// Evaluate an expression that has already had its variables substituted.
pub fn evaluate(text: &str) -> RunResult<f64> {
    if text.len() > MAX_LEN {
        return Err(invalid(text, "too long"));
    }
    let mut p = Parser {
        text,
        bytes: text.as_bytes(),
        pos: 0,
        depth: 0,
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
        while let Some(op @ (b'*' | b'/')) = self.peek() {
            self.pos += 1;
            let rhs = self.unary()?;
            if op == b'/' && rhs == 0.0 {
                return Err(invalid(self.text, "division by zero"));
            }
            value = if op == b'*' { value * rhs } else { value / rhs };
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
            _ => self.atom(),
        }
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
            _ => Err(invalid(self.text, "expected a number")),
        }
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
    fn rejects_bad_expressions() {
        for bad in ["", "1+", "(1", "1)", "x", "1/0", "1..2", "#v#"] {
            assert!(evaluate(bad).is_err(), "{bad}");
        }
        assert!(evaluate(&"(".repeat(MAX_DEPTH + 1)).is_err());
        assert!(evaluate(&"-".repeat(10_000)).is_err());
    }
}
