//! Turning a method's steps into operations with their jumps worked out.
//!
//! Every step keeps its position, so `Go To Step` targets and the run log use
//! the same numbers as MM4. Block structure (If…End If, Begin Loop…Loop Until)
//! is built from the enabled steps; disabled steps do nothing.

use crate::error::{RunError, RunResult};
use mm4_format::{Method, Step, Value};

/// A value given either directly or through a variable.
#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    Text(String),
    Var(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operator {
    Eq,
    Gt,
    Lt,
    Ge,
    Le,
    Matches,
    BeginsWith,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub var: String,
    pub op: Operator,
    pub value: Operand,
}

/// What one step does.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    /// A disabled step.
    Skip,
    /// `next` is the following Else If, Else or End If.
    If {
        cond: Condition,
        next: usize,
    },
    /// Reached directly after a taken branch: jump to `end`.
    ElseIf {
        cond: Condition,
        next: usize,
        end: usize,
    },
    Else {
        end: usize,
    },
    EndIf,
    BeginLoop {
        var: String,
        start: Operand,
    },
    /// `body` is the step after Begin Loop.
    LoopUntil {
        cond: Condition,
        step: f64,
        body: usize,
    },
    /// `after` is the step after the loop's Loop Until.
    Break {
        after: usize,
    },
    Label,
    Comment {
        text: String,
        log: bool,
    },
    GoTo {
        target: Operand,
    },
    Expression {
        expr: String,
        var: String,
        clear: bool,
    },
    StringBuilder {
        text: String,
        var: String,
    },
    ListParse {
        list: String,
        delimiter: String,
        option: u32,
        index: Operand,
        output: String,
    },
    /// ListBuilder: action 0 appends; action 1 inserts at `insert_at` (from 0).
    ListAppend {
        list: String,
        delimiter: String,
        element: Operand,
        insert_at: Option<Operand>,
    },
    TimeStamp {
        var: String,
    },
    Wait {
        seconds: Operand,
        since: Option<String>,
    },
    UserInput {
        var: String,
        prompt: Operand,
    },
    ShowMessage {
        message: Operand,
    },
    WriteToOutput {
        text: String,
        var: Option<String>,
    },
    RunSub {
        file: String,
    },
    Stop,
    Exit,
    Abort {
        message: Operand,
    },
    /// Not handled by the runner itself (or a variant it doesn't support yet).
    Device,
    Unsupported {
        why: String,
    },
}

/// A method ready to run.
#[derive(Debug, Clone)]
pub struct Program {
    pub ops: Vec<Op>,
}

impl Program {
    /// Compile with commands recognised by name: a step is the runner's own
    /// unless its name carries a device label such as `Aspirate(VVP96)`.
    pub fn compile(method: &Method) -> RunResult<Program> {
        Program::compile_with(method, &|s: &Step| s.device_label().is_none())
    }

    /// Compile, with `is_core` saying which steps belong to MM4's own (Core)
    /// device. Device plug-ins can reuse names: the theta modules have their
    /// own `Wait`, which waits for the module rather than for a time.
    pub fn compile_with(method: &Method, is_core: &dyn Fn(&Step) -> bool) -> RunResult<Program> {
        let mut ops: Vec<Op> = method
            .steps
            .iter()
            .enumerate()
            .map(|(i, s)| match (s.enabled, is_core(s)) {
                (false, _) => Ok(Op::Skip),
                (true, true) => op_for(s, i),
                (true, false) => Ok(Op::Device),
            })
            .collect::<RunResult<_>>()?;
        link_blocks(&mut ops)?;
        Ok(Program { ops })
    }
}

fn structure(position: usize, message: impl Into<String>) -> RunError {
    RunError::Structure {
        position,
        message: message.into(),
    }
}

/// A parameter's text: `None` for a missing parameter, `<Null/>` or an empty value.
fn text(step: &Step, key: &str) -> Option<String> {
    let v = step.parameter(key)?;
    let s = match v {
        Value::Text(s) | Value::Guid(s) => s.clone(),
        Value::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
        Value::Byte(n) => n.to_string(),
        Value::Int16(n) => n.to_string(),
        Value::Int32(n) => n.to_string(),
        Value::UInt32(n) => n.to_string(),
        Value::Double(n) => crate::vars::format_number(*n),
        Value::Other { raw, .. } | Value::Unparsed { raw, .. } => raw.clone(),
    };
    (!s.is_empty()).then_some(s)
}

fn flag(step: &Step, key: &str) -> bool {
    text(step, key).is_some_and(|s| s.eq_ignore_ascii_case("true"))
}

fn need(step: &Step, key: &str, position: usize) -> RunResult<String> {
    text(step, key).ok_or_else(|| structure(position, format!("{} has no {key}", step.command())))
}

/// `value` unless the variable parameter `var_key` names a variable.
fn operand(step: &Step, value_key: &str, var_key: &str) -> Operand {
    match text(step, var_key) {
        Some(var) => Operand::Var(var),
        None => Operand::Text(text(step, value_key).unwrap_or_default()),
    }
}

fn condition(step: &Step, position: usize) -> RunResult<Condition> {
    let op = match need(step, "Operator", position)?.as_str() {
        "==" => Operator::Eq,
        ">" => Operator::Gt,
        "<" => Operator::Lt,
        ">=" => Operator::Ge,
        "<=" => Operator::Le,
        "Matches" => Operator::Matches,
        "BeginsWith" => Operator::BeginsWith,
        other => return Err(structure(position, format!("unknown operator {other:?}"))),
    };
    let value = if flag(step, "UseValueVariable") {
        Operand::Var(need(step, "ValueVariable", position)?)
    } else {
        Operand::Text(text(step, "VariableValue").unwrap_or_default())
    };
    Ok(Condition {
        var: need(step, "VariableName", position)?,
        op,
        value,
    })
}

fn op_for(step: &Step, i: usize) -> RunResult<Op> {
    Ok(match step.command() {
        "If" => Op::If {
            cond: condition(step, i)?,
            next: 0,
        },
        "Else If" => Op::ElseIf {
            cond: condition(step, i)?,
            next: 0,
            end: 0,
        },
        "Else" => Op::Else { end: 0 },
        "End If" => Op::EndIf,
        "Begin Loop" => Op::BeginLoop {
            var: need(step, "VariableName", i)?,
            start: operand(step, "VariableValue", "VariableValueVariable"),
        },
        "Loop Until" => {
            let step_size = match text(step, "StepSize") {
                Some(s) => crate::vars::parse_number(&s)
                    .ok_or_else(|| structure(i, format!("StepSize {s:?} is not a number")))?,
                None => 1.0,
            };
            Op::LoopUntil {
                cond: condition(step, i)?,
                step: step_size,
                body: 0,
            }
        }
        "Break" => Op::Break { after: 0 },
        "Section" | "End Section" => Op::Label,
        "Comment" => Op::Comment {
            text: text(step, "Comment").unwrap_or_default(),
            log: flag(step, "OutputLog"),
        },
        "Go To Step" => Op::GoTo {
            target: operand(step, "TargetStep", "TargetStepVariable"),
        },
        "Expression" => Op::Expression {
            expr: text(step, "Expression").unwrap_or_default(),
            var: need(step, "AssignToVariable", i)?,
            clear: text(step, "ClearVariable").is_none_or(|s| s.eq_ignore_ascii_case("true")),
        },
        "String Builder" => Op::StringBuilder {
            text: text(step, "Expression").unwrap_or_default(),
            var: need(step, "AssignToVariable", i)?,
        },
        "ListParser" => {
            let option = need(step, "ParsingOption", i)?;
            let option = option
                .parse()
                .map_err(|_| structure(i, format!("ParsingOption {option:?} is not a number")))?;
            Op::ListParse {
                list: need(step, "ListVariable", i)?,
                delimiter: need(step, "Delimiter", i)?,
                option,
                index: operand(step, "ListIndex", "SelectionVariableName"),
                output: need(step, "OutputVariable", i)?,
            }
        }
        "ListBuilder" => {
            let insert_at = match text(step, "Action").as_deref() {
                Some("0") => None,
                Some("1") => Some(operand(step, "InsertIndex", "InsertIndexVariable")),
                other => {
                    return Ok(Op::Unsupported {
                        why: format!("ListBuilder action {}", other.unwrap_or("(none)")),
                    })
                }
            };
            Op::ListAppend {
                list: need(step, "ListVariable", i)?,
                delimiter: need(step, "Delimiter", i)?,
                element: operand(step, "NewElement", "NewElementVariable"),
                insert_at,
            }
        }
        "TimeStamp" => {
            if flag(step, "UseCustomFormat") {
                Op::Unsupported {
                    why: "TimeStamp with a custom format".into(),
                }
            } else {
                Op::TimeStamp {
                    var: need(step, "VariableName", i)?,
                }
            }
        }
        "Wait" => Op::Wait {
            seconds: operand(step, "Duration", "DurationVariable"),
            since: text(step, "TimestampVariable"),
        },
        "User Input" => Op::UserInput {
            var: need(step, "VariableName", i)?,
            prompt: operand(step, "UserPrompt", "UserPromptVariable"),
        },
        "Show Message" => Op::ShowMessage {
            message: operand(step, "Message", "MessageVariable"),
        },
        "Write To Output" => Op::WriteToOutput {
            text: text(step, "Output").unwrap_or_default(),
            var: text(step, "OutputVariable"),
        },
        "Run Sub" => {
            if text(step, "FilenameVariable").is_some() {
                Op::Unsupported {
                    why: "Run Sub with a file name from a variable".into(),
                }
            } else if !text(step, "WaitForExecution").is_none_or(|s| s.eq_ignore_ascii_case("true"))
            {
                Op::Unsupported {
                    why: "Run Sub without waiting (concurrent sub-methods)".into(),
                }
            } else {
                Op::RunSub {
                    file: need(step, "Filename", i)?,
                }
            }
        }
        "Stop" => Op::Stop,
        "Exit method" => Op::Exit,
        "Abort Method" => Op::Abort {
            message: operand(step, "Message", "MessageVariable"),
        },
        _ => Op::Device,
    })
}

/// Fill in the jump targets of block commands.
fn link_blocks(ops: &mut [Op]) -> RunResult<()> {
    enum Open {
        If {
            branches: Vec<usize>,
            has_else: bool,
        },
        Loop {
            begin: usize,
            breaks: Vec<usize>,
        },
    }
    let mut stack: Vec<(usize, Open)> = Vec::new();
    for i in 0..ops.len() {
        match &ops[i] {
            Op::If { .. } => stack.push((
                i,
                Open::If {
                    branches: vec![i],
                    has_else: false,
                },
            )),
            Op::ElseIf { .. } | Op::Else { .. } => {
                let is_else = matches!(ops[i], Op::Else { .. });
                let Some((_, Open::If { branches, has_else })) = stack.last_mut() else {
                    return Err(structure(i, "Else outside an If block"));
                };
                if *has_else {
                    return Err(structure(i, "branch after Else"));
                }
                branches.push(i);
                *has_else = is_else;
            }
            Op::EndIf => {
                let Some((_, Open::If { branches, .. })) = stack.pop() else {
                    return Err(structure(i, "End If without If"));
                };
                // Each branch's `next` is the following branch (or End If);
                // every Else If / Else ends the block when reached from above.
                for (k, &b) in branches.iter().enumerate() {
                    let next = branches.get(k + 1).copied().unwrap_or(i);
                    match &mut ops[b] {
                        Op::If { next: n, .. } => *n = next,
                        Op::ElseIf { next: n, end, .. } => {
                            *n = next;
                            *end = i;
                        }
                        Op::Else { end } => *end = i,
                        _ => {}
                    }
                }
            }
            Op::BeginLoop { .. } => stack.push((
                i,
                Open::Loop {
                    begin: i,
                    breaks: Vec::new(),
                },
            )),
            Op::Break { .. } => {
                let Some((_, Open::Loop { breaks, .. })) = stack
                    .iter_mut()
                    .rev()
                    .find(|(_, o)| matches!(o, Open::Loop { .. }))
                else {
                    return Err(structure(i, "Break outside a loop"));
                };
                breaks.push(i);
            }
            Op::LoopUntil { .. } => {
                let Some((_, Open::Loop { begin, breaks })) = stack.pop() else {
                    return Err(structure(i, "Loop Until without Begin Loop"));
                };
                if let Op::LoopUntil { body, .. } = &mut ops[i] {
                    *body = begin + 1;
                }
                for b in breaks {
                    if let Op::Break { after } = &mut ops[b] {
                        *after = i + 1;
                    }
                }
            }
            _ => {}
        }
    }
    if let Some((i, open)) = stack.pop() {
        let what = match open {
            Open::If { .. } => "If has no End If",
            Open::Loop { .. } => "Begin Loop has no Loop Until",
        };
        return Err(structure(i, what));
    }
    Ok(())
}
