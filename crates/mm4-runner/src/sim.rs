//! Simulation: a virtual clock, devices that only log, and scripted answers.

use crate::error::{RunError, RunResult};
use crate::run::{Clock, Context, DeviceCall, Devices, Host};
use std::collections::BTreeMap;

/// Virtual time: sleeping just moves the clock forward.
#[derive(Debug, Clone)]
pub struct SimClock {
    now: f64,
}

impl SimClock {
    /// Start at this many seconds since the Unix epoch.
    pub fn starting_at(epoch_seconds: f64) -> Self {
        SimClock { now: epoch_seconds }
    }
}

impl Clock for SimClock {
    fn now(&self) -> f64 {
        self.now
    }
    fn sleep(&mut self, seconds: f64) {
        if seconds.is_finite() && seconds > 0.0 {
            self.now += seconds;
        }
    }
}

/// Devices that accept every command, take the step's `EstimateTime`, and
/// write what they were asked to do into the run log.
#[derive(Debug, Default)]
pub struct SimDevices {
    /// Commands received, as `device: command`.
    pub calls: Vec<String>,
    /// Variables a command sets, keyed by command name (for example the
    /// BioShake status variable a Go To loop polls).
    pub sets: BTreeMap<String, Vec<(String, String)>>,
}

impl Devices for SimDevices {
    fn execute(&mut self, call: &DeviceCall<'_>, ctx: &mut Context<'_>) -> RunResult<()> {
        let device = call
            .device
            .map(|d| d.name.as_str())
            .or_else(|| call.step.device_label())
            .unwrap_or("unknown device");
        let params: Vec<String> = call
            .step
            .parameters
            .iter()
            .filter(|p| p.key != "VID")
            .filter_map(|p| Some(format!("{}={}", p.key, short(p.value.as_ref()?))))
            .take(6)
            .collect();
        let more = call.step.parameters.len().saturating_sub(params.len() + 1);
        let mut text = format!("{device}: {}", call.step.command());
        if !params.is_empty() {
            text.push_str(&format!(" ({}", params.join(", ")));
            if more > 0 {
                text.push_str(&format!(", +{more} more"));
            }
            text.push(')');
        }
        if call.device.is_none() {
            text.push_str(" [device not in Workspace.config]");
        }
        self.calls
            .push(format!("{device}: {}", call.step.command()));
        ctx.note(text);
        if let Some(sets) = self.sets.get(&call.step.command_name) {
            for (k, v) in sets {
                ctx.vars.set(k, v.clone())?;
            }
        }
        ctx.clock
            .sleep(call.step.estimate_time.unwrap_or(0.0).max(0.0));
        Ok(())
    }
}

fn short(v: &mm4_format::Value) -> String {
    use mm4_format::Value::*;
    let s = match v {
        Text(s) | Guid(s) => s.clone(),
        Bool(b) => b.to_string(),
        Byte(n) => n.to_string(),
        Int16(n) => n.to_string(),
        Int32(n) => n.to_string(),
        UInt32(n) => n.to_string(),
        Double(n) => crate::vars::format_number(*n),
        Other { raw, .. } | Unparsed { raw, .. } => raw.clone(),
    };
    if s.chars().count() > 30 {
        format!("{}…", s.chars().take(29).collect::<String>())
    } else {
        s
    }
}

/// Answers prompts from a list: by variable name first, then a default.
#[derive(Debug, Default)]
pub struct ScriptedHost {
    pub answers: BTreeMap<String, Vec<String>>,
    pub default_answer: Option<String>,
    pub messages: Vec<String>,
}

impl ScriptedHost {
    /// Add an answer for a variable; several answers are used in order.
    pub fn answer(&mut self, var: &str, value: &str) {
        self.answers
            .entry(var.to_owned())
            .or_default()
            .push(value.to_owned());
    }
}

impl Host for ScriptedHost {
    fn ask(&mut self, prompt: &str, var: &str) -> RunResult<String> {
        if let Some(queue) = self.answers.get_mut(var) {
            if queue.len() > 1 {
                return Ok(queue.remove(0));
            }
            if let Some(last) = queue.first() {
                return Ok(last.clone());
            }
        }
        self.default_answer.clone().ok_or_else(|| {
            RunError::Host(format!(
                "no answer for {var} ({prompt:?}); pass --answer {var}=VALUE"
            ))
        })
    }

    fn show(&mut self, message: &str) {
        self.messages.push(message.to_owned());
    }
}
