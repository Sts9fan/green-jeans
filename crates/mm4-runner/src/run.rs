//! Running a program: flow control, variables, the run log, and the hooks for
//! devices, the operator and the clock.

use crate::error::{RunError, RunResult};
use crate::expr;
use crate::program::{Condition, Op, Operand, Operator, Program};
use crate::time;
use crate::vars::{format_number, parse_number, Variables};
use mm4_format::{Device, Method, Step, Workspace};
use serde::Serialize;

/// Most steps one run may execute, so a method that loops forever ends.
pub const DEFAULT_STEP_LIMIT: u64 = 1_000_000;
/// Deepest Run Sub nesting.
pub const MAX_SUB_DEPTH: usize = 16;
/// Longest single wait accepted, in seconds (one week).
pub const MAX_WAIT_SECONDS: f64 = 7.0 * 24.0 * 3600.0;

/// Where time comes from: real time on hardware, virtual time in simulation.
pub trait Clock {
    /// Seconds since the Unix epoch.
    fn now(&self) -> f64;
    /// Wait this many seconds.
    fn sleep(&mut self, seconds: f64);
    /// A Wait step's wait: up to `seconds`, returning how long it really
    /// waited (less when the operator skipped it).
    fn wait(&mut self, seconds: f64) -> f64 {
        self.sleep(seconds);
        seconds
    }
}

/// The operator: prompts and messages.
pub trait Host {
    /// Ask a question and return the answer.
    fn ask(&mut self, prompt: &str, var: &str) -> RunResult<String>;
    /// Show a message (MM4 waits for OK).
    fn show(&mut self, message: &str);
}

/// One device step to run.
pub struct DeviceCall<'a> {
    pub method: &'a str,
    pub position: usize,
    pub step: &'a Step,
    /// The device from `Workspace.config`, when the step's id is listed there.
    pub device: Option<&'a Device>,
}

/// The device layer: pipettors, shakers, grippers, axes, outputs…
pub trait Devices {
    fn execute(&mut self, call: &DeviceCall<'_>, ctx: &mut Context<'_>) -> RunResult<()>;

    /// Called once when the top-level method ends, however it ends.
    fn finish(&mut self, ctx: &mut Context<'_>, outcome: &Outcome) {
        let _ = (ctx, outcome);
    }
}

/// What happened, in order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Event {
    /// Seconds since the run started.
    pub at: f64,
    pub method: String,
    #[serde(flatten)]
    pub kind: EventKind,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum EventKind {
    MethodStarted,
    CommandStarted { position: usize, command: String },
    CommandCompleted { position: usize, command: String },
    Message { text: String },
    Answer { var: String, value: String },
    Output { text: String },
    Note { text: String },
    MethodCompleted,
    MethodStopped { position: usize },
    MethodAborted { position: usize, message: String },
    MethodFailed { position: usize, error: String },
}

/// Shared state of a run, handed to devices.
pub struct Context<'c> {
    pub vars: Variables,
    pub clock: &'c mut dyn Clock,
    started: f64,
    pub events: Vec<Event>,
    method: String,
}

impl Context<'_> {
    /// Seconds since the run started.
    pub fn elapsed(&self) -> f64 {
        self.clock.now() - self.started
    }

    /// Add a note to the run log for the current method.
    pub fn note(&mut self, text: impl Into<String>) {
        self.log(EventKind::Note { text: text.into() });
    }

    fn log(&mut self, kind: EventKind) {
        let at = self.elapsed();
        self.events.push(Event {
            at,
            method: self.method.clone(),
            kind,
        });
    }
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    Completed,
    Stopped { position: usize },
    Aborted { position: usize, message: String },
    Failed { position: usize, error: String },
}

/// The result of a run.
pub struct Report {
    pub outcome: Outcome,
    pub events: Vec<Event>,
    pub vars: Variables,
    pub steps_executed: u64,
}

/// Runs methods from one workspace.
pub struct Runner<'a> {
    pub workspace: &'a Workspace,
    pub devices: &'a mut dyn Devices,
    pub host: &'a mut dyn Host,
    pub step_limit: u64,
}

enum Flow {
    Next,
    Jump(usize),
    End(End),
}

enum End {
    Exit,
    Stop,
    Abort(String),
}

impl<'a> Runner<'a> {
    pub fn new(
        workspace: &'a Workspace,
        devices: &'a mut dyn Devices,
        host: &'a mut dyn Host,
    ) -> Self {
        Runner {
            workspace,
            devices,
            host,
            step_limit: DEFAULT_STEP_LIMIT,
        }
    }

    /// Run a method. Workspace variables are visible; `vars` are set on top.
    pub fn run(
        &mut self,
        name: &str,
        method: &Method,
        vars: Variables,
        clock: &mut dyn Clock,
    ) -> Report {
        let mut start_vars = Variables::default();
        for (k, v) in &self.workspace.variables {
            let _ = start_vars.set(k, v.clone());
        }
        for (k, v) in vars.iter() {
            let _ = start_vars.set(k, v);
        }
        let started = clock.now();
        let mut ctx = Context {
            vars: start_vars,
            clock,
            started,
            events: Vec::new(),
            method: name.to_owned(),
        };
        let mut executed = 0u64;
        let outcome = match self.compile(method) {
            Ok(program) => self.run_program(name, method, &program, &mut ctx, &mut executed, 0),
            Err(e) => {
                ctx.log(EventKind::MethodFailed {
                    position: 0,
                    error: e.to_string(),
                });
                Outcome::Failed {
                    position: 0,
                    error: e.to_string(),
                }
            }
        };
        self.devices.finish(&mut ctx, &outcome);
        Report {
            outcome,
            events: ctx.events,
            vars: ctx.vars,
            steps_executed: executed,
        }
    }

    /// A step is MM4's own when its device is the workspace's Core device.
    /// MM4's own steps always carry that id, so a step whose device isn't
    /// listed belongs to a device that was removed from the workspace. Only a
    /// workspace without a Core device falls back to the name (no `(label)`).
    fn compile(&self, method: &Method) -> RunResult<Program> {
        let ws = self.workspace;
        let has_core = ws.devices.iter().any(|d| d.class_name == "Core");
        Program::compile_with(method, &|s: &Step| match ws.device(&s.device_id) {
            Some(d) => d.class_name == "Core",
            None if has_core => false,
            None => s.device_label().is_none(),
        })
    }

    fn run_program(
        &mut self,
        name: &str,
        method: &Method,
        program: &Program,
        ctx: &mut Context<'_>,
        executed: &mut u64,
        depth: usize,
    ) -> Outcome {
        let outer = std::mem::replace(&mut ctx.method, name.to_owned());
        ctx.log(EventKind::MethodStarted);
        let mut pc = 0usize;
        let outcome = loop {
            let Some(op) = program.ops.get(pc) else {
                ctx.log(EventKind::MethodCompleted);
                break Outcome::Completed;
            };
            let Some(step) = method.steps.get(pc) else {
                break Outcome::Failed {
                    position: pc,
                    error: "step out of range".into(),
                };
            };
            if *executed >= self.step_limit {
                let error = RunError::StepLimit(*executed).to_string();
                ctx.log(EventKind::MethodFailed {
                    position: pc,
                    error: error.clone(),
                });
                break Outcome::Failed {
                    position: pc,
                    error,
                };
            }
            if matches!(op, Op::Skip) {
                pc += 1;
                continue;
            }
            *executed += 1;
            let command = step.command_name.clone();
            ctx.log(EventKind::CommandStarted {
                position: pc,
                command: command.clone(),
            });
            match self.step(name, &program.ops, op, step, pc, ctx, executed, depth) {
                Ok(flow) => {
                    ctx.log(EventKind::CommandCompleted {
                        position: pc,
                        command,
                    });
                    match flow {
                        Flow::Next => pc += 1,
                        Flow::Jump(to) => pc = to,
                        Flow::End(End::Exit) => {
                            ctx.log(EventKind::MethodCompleted);
                            break Outcome::Completed;
                        }
                        Flow::End(End::Stop) => {
                            ctx.log(EventKind::MethodStopped { position: pc });
                            break Outcome::Stopped { position: pc };
                        }
                        Flow::End(End::Abort(message)) => {
                            ctx.log(EventKind::MethodAborted {
                                position: pc,
                                message: message.clone(),
                            });
                            break Outcome::Aborted {
                                position: pc,
                                message,
                            };
                        }
                    }
                }
                Err(e) => {
                    let error = e.to_string();
                    ctx.log(EventKind::MethodFailed {
                        position: pc,
                        error: error.clone(),
                    });
                    break Outcome::Failed {
                        position: pc,
                        error,
                    };
                }
            }
        };
        ctx.method = outer;
        outcome
    }

    #[allow(clippy::too_many_arguments)]
    fn step(
        &mut self,
        name: &str,
        ops: &[Op],
        op: &Op,
        step: &Step,
        pc: usize,
        ctx: &mut Context<'_>,
        executed: &mut u64,
        depth: usize,
    ) -> RunResult<Flow> {
        Ok(match op {
            Op::Skip | Op::Label | Op::EndIf => Flow::Next,
            Op::If { cond, next } => {
                if test(cond, &ctx.vars)? {
                    Flow::Next
                } else {
                    next_branch(ops, *next, &ctx.vars)?
                }
            }
            // Reached by falling out of the branch above: the block is done.
            Op::ElseIf { end, .. } | Op::Else { end } => Flow::Jump(*end + 1),
            Op::BeginLoop { var, start } => {
                let v = resolve(start, &ctx.vars)?;
                ctx.vars.set(var, v)?;
                Flow::Next
            }
            Op::LoopUntil { cond, step, body } => {
                let current = number(&ctx.vars, &cond.var)?;
                ctx.vars.set(&cond.var, format_number(current + step))?;
                if test(cond, &ctx.vars)? {
                    Flow::Next
                } else {
                    Flow::Jump(*body)
                }
            }
            Op::Break { after } => Flow::Jump(*after),
            Op::Comment { text, log } => {
                if *log {
                    let t = ctx.vars.substitute(text)?;
                    ctx.log(EventKind::Output { text: t });
                }
                Flow::Next
            }
            Op::GoTo { target } => {
                let t = resolve(target, &ctx.vars)?;
                let to = t
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n < ops.len())
                    .ok_or_else(|| {
                        RunError::Invalid(format!("Go To Step target {t:?} is not a step"))
                    })?;
                Flow::Jump(to)
            }
            Op::Expression {
                expr: text,
                var,
                clear,
            } => {
                let value = if text.trim().is_empty() {
                    String::new()
                } else {
                    let vars = &ctx.vars;
                    let lookup = |name: &str| vars.get(name).and_then(crate::vars::parse_number);
                    let n = expr::evaluate_with(&vars.substitute(text)?, &lookup)?;
                    if *clear {
                        format_number(n)
                    } else {
                        let old = match ctx.vars.get(var) {
                            Some(s) if !s.trim().is_empty() => number(&ctx.vars, var)?,
                            _ => 0.0,
                        };
                        format_number(old + n)
                    }
                };
                ctx.vars.set(var, value)?;
                Flow::Next
            }
            Op::StringBuilder { text, var } => {
                let v = ctx.vars.substitute(text)?;
                ctx.vars.set(var, v)?;
                Flow::Next
            }
            Op::ListParse {
                list,
                delimiter,
                option,
                index,
                output,
            } => {
                let items: Vec<String> = ctx
                    .vars
                    .require(list)?
                    .split(delimiter.as_str())
                    .map(str::to_owned)
                    .collect();
                let value = match option {
                    0 => {
                        let i = resolve(index, &ctx.vars)?;
                        let n = parse_number(&i)
                            .filter(|n| n.fract() == 0.0 && *n >= 0.0)
                            .ok_or_else(|| {
                                RunError::Invalid(format!(
                                    "list position {i:?} is not a whole number"
                                ))
                            })?;
                        // Whole and not negative, checked above.
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        let n = n as usize;
                        items.get(n).cloned().ok_or_else(|| {
                            RunError::Invalid(format!(
                                "{list} has {} elements; there is no element {n}",
                                items.len()
                            ))
                        })?
                    }
                    3 => items.len().to_string(),
                    other => {
                        return Err(RunError::NotSupported(format!("ListParser option {other}")))
                    }
                };
                ctx.vars.set(output, value)?;
                Flow::Next
            }
            Op::ListAppend {
                list,
                delimiter,
                element,
                insert_at,
            } => {
                let e = resolve(element, &ctx.vars)?;
                let current = ctx.vars.get(list).unwrap_or_default();
                let joined = match insert_at {
                    None if current.is_empty() => e,
                    None => format!("{current}{delimiter}{e}"),
                    Some(at) => {
                        // MM4: "a,b" with X at position 1 gives "a,X,b" (check 08).
                        let at = resolve(at, &ctx.vars)?;
                        let n = parse_number(&at)
                            .filter(|n| n.fract() == 0.0 && *n >= 0.0)
                            .ok_or_else(|| {
                                RunError::Invalid(format!(
                                    "insert position {at:?} is not a whole number"
                                ))
                            })?;
                        let mut items: Vec<&str> = if current.is_empty() {
                            Vec::new()
                        } else {
                            current.split(delimiter.as_str()).collect()
                        };
                        // Whole and not negative, checked above.
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        let n = n as usize;
                        if n > items.len() {
                            return Err(RunError::Invalid(format!(
                                "{list} has {} elements; can't insert at position {n}",
                                items.len()
                            )));
                        }
                        items.insert(n, &e);
                        items.join(delimiter)
                    }
                };
                ctx.vars.set(list, joined)?;
                Flow::Next
            }
            Op::TimeStamp { var } => {
                let stamp = time::timestamp_value(ctx.clock.now());
                ctx.vars.set(var, stamp)?;
                Flow::Next
            }
            Op::Wait { seconds, since } => {
                let s = resolve(seconds, &ctx.vars)?;
                let secs = parse_number(&s)
                    .filter(|n| *n >= 0.0 && *n <= MAX_WAIT_SECONDS)
                    .ok_or_else(|| {
                        RunError::Invalid(format!("wait time {s:?} is not a number of seconds"))
                    })?;
                let remaining = match since {
                    Some(var) => {
                        let stamp = ctx.vars.require(var)?.to_owned();
                        let t = time::parse_timestamp(&stamp).ok_or_else(|| {
                            RunError::Invalid(format!("{var} = {stamp:?} is not a time stamp"))
                        })?;
                        (t + secs - ctx.clock.now()).max(0.0)
                    }
                    None => secs,
                };
                let waited = ctx.clock.wait(remaining);
                if remaining - waited > 0.001 {
                    ctx.note(format!(
                        "Wait skipped by the operator after {waited:.1} s of {remaining:.1} s"
                    ));
                }
                Flow::Next
            }
            Op::UserInput { var, prompt } => {
                let p = resolve(prompt, &ctx.vars)?;
                let p = ctx.vars.substitute(&p)?;
                let answer = self.host.ask(&p, var)?;
                ctx.log(EventKind::Answer {
                    var: var.clone(),
                    value: answer.clone(),
                });
                ctx.vars.set(var, answer)?;
                Flow::Next
            }
            Op::ShowMessage { message } => {
                let m = ctx.vars.substitute(&resolve(message, &ctx.vars)?)?;
                ctx.log(EventKind::Message { text: m.clone() });
                self.host.show(&m);
                Flow::Next
            }
            Op::WriteToOutput { text, var } => {
                // With an output variable MM4 writes only its value, not the
                // text (seen in every check's log, 27 Nov 2026).
                let t = match var {
                    Some(v) => ctx.vars.require(v)?.to_owned(),
                    None => ctx.vars.substitute(text)?,
                };
                ctx.log(EventKind::Output { text: t });
                Flow::Next
            }
            Op::RunSub { file } => {
                if depth + 1 > MAX_SUB_DEPTH {
                    return Err(RunError::SubMethodDepth(MAX_SUB_DEPTH));
                }
                let wanted = normalise(file);
                let mf = self
                    .workspace
                    .methods
                    .iter()
                    .find(|m| !m.archived && normalise(&m.path.to_string_lossy()) == wanted)
                    .ok_or_else(|| {
                        RunError::Invalid(format!("sub-method {file:?} is not in the workspace"))
                    })?;
                let sub = mf
                    .method
                    .as_ref()
                    .map_err(|e| RunError::Invalid(format!("sub-method {file:?}: {e}")))?;
                let program = self.compile(sub)?;
                let sub_name = mf.path.to_string_lossy().into_owned();
                match self.run_program(&sub_name, sub, &program, ctx, executed, depth + 1) {
                    Outcome::Completed => Flow::Next,
                    Outcome::Stopped { .. } => Flow::End(End::Stop),
                    Outcome::Aborted { message, .. } => Flow::End(End::Abort(message)),
                    Outcome::Failed { position, error } => {
                        return Err(RunError::Invalid(format!(
                            "sub-method {sub_name} failed at step {position}: {error}"
                        )))
                    }
                }
            }
            Op::Stop => Flow::End(End::Stop),
            Op::Exit => Flow::End(End::Exit),
            Op::Abort { message } => {
                let m = ctx.vars.substitute(&resolve(message, &ctx.vars)?)?;
                Flow::End(End::Abort(m))
            }
            Op::Unsupported { why } => return Err(RunError::NotSupported(why.clone())),
            Op::Device => {
                let device = self.workspace.device(&step.device_id);
                let call = DeviceCall {
                    method: name,
                    position: pc,
                    step,
                    device,
                };
                self.devices.execute(&call, ctx)?;
                Flow::Next
            }
        })
    }
}

/// After a false If or Else If, find the branch to run: the first Else If
/// whose condition holds, else the Else, else the step after End If.
fn next_branch(ops: &[Op], mut at: usize, vars: &Variables) -> RunResult<Flow> {
    // Each hop moves forward, so this ends within `ops.len()` hops.
    for _ in 0..=ops.len() {
        match ops.get(at) {
            Some(Op::ElseIf { cond, next, .. }) => {
                if test(cond, vars)? {
                    return Ok(Flow::Jump(at + 1));
                }
                at = *next;
            }
            Some(Op::Else { .. } | Op::EndIf) => return Ok(Flow::Jump(at + 1)),
            _ => {
                return Err(RunError::Invalid(format!(
                    "If block is broken at step {at}"
                )))
            }
        }
    }
    Err(RunError::Invalid("If block does not end".into()))
}

fn resolve(operand: &Operand, vars: &Variables) -> RunResult<String> {
    match operand {
        Operand::Text(t) => Ok(t.clone()),
        // A variable, or an expression over variables (`Col_Sample + 1`).
        Operand::Var(v) => vars.value_of(v),
    }
}

fn number(vars: &Variables, name: &str) -> RunResult<f64> {
    let v = vars.value_of(name)?;
    let v = v.as_str();
    parse_number(v).ok_or_else(|| RunError::Invalid(format!("{name} = {v:?} is not a number")))
}

/// Compare a variable with a value. Numbers compare as numbers when both sides
/// are numbers; `Matches` and `BeginsWith` ignore case.
pub fn test(cond: &Condition, vars: &Variables) -> RunResult<bool> {
    let left = vars.value_of(&cond.var)?;
    let left = left.as_str();
    let right = resolve(&cond.value, vars)?;
    let numbers = parse_number(left).zip(parse_number(&right));
    Ok(match cond.op {
        Operator::Matches => left.trim().eq_ignore_ascii_case(right.trim()),
        Operator::BeginsWith => left
            .trim()
            .to_lowercase()
            .starts_with(&right.trim().to_lowercase()),
        op => match numbers {
            Some((a, b)) => match op {
                Operator::Eq => a == b,
                Operator::Gt => a > b,
                Operator::Lt => a < b,
                Operator::Ge => a >= b,
                Operator::Le => a <= b,
                Operator::Matches | Operator::BeginsWith => false,
            },
            None => {
                let (a, b) = (left.trim(), right.trim());
                match op {
                    Operator::Eq => a == b,
                    Operator::Gt => a > b,
                    Operator::Lt => a < b,
                    Operator::Ge => a >= b,
                    Operator::Le => a <= b,
                    Operator::Matches | Operator::BeginsWith => false,
                }
            }
        },
    })
}

/// Compare file names the way Windows does: `\` or `/`, any case.
fn normalise(path: &str) -> String {
    path.replace('\\', "/").to_lowercase()
}
