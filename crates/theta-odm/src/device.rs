//! theta ODM steps in MM4 methods: Temperature, Temperature off, Shake, Wait,
//! Stop, Make safe, Clamp, Unclamp, Home and Read telemetry.
//!
//! Behaviour follows the plug-in's own step descriptions (for example
//! Temperature "within ±0.5 °C, fails if not reached in 30 min").

use crate::config::ModuleConfig;
use crate::module::{Clamp, Direction, Module, ModuleError, SimModule, SimSettings, Status};
use crate::product::{Product, MAX_SHAKE_SECONDS, MIN_RPM};
use mm4_format::{Step, Value, Workspace};
use mm4_runner::vars::parse_number;
use mm4_runner::{Context, DeviceCall, Devices, Outcome, RunError, RunResult};
use std::collections::BTreeMap;

/// The plug-in's device class in `Workspace.config`.
pub const CLASS_NAME: &str = "theta ODM";
/// "Within ±0.5 °C".
pub const AT_TEMPERATURE_C: f64 = 0.5;
/// "Fails if not reached in 30 min".
pub const REACH_TIMEOUT_S: f64 = 30.0 * 60.0;
/// How often a waiting step checks the module.
pub const POLL_S: f64 = 1.0;

struct Entry {
    module: Box<dyn Module>,
    /// Switch temperature off when the method ends.
    off_at_end: bool,
}

/// Every theta ODM module in a workspace, plus whatever handles other devices.
pub struct ThetaDevices<'o> {
    modules: BTreeMap<String, Entry>,
    others: &'o mut dyn Devices,
}

impl<'o> ThetaDevices<'o> {
    /// Simulated modules for every theta ODM device in the workspace. Real
    /// (non-demo) modules are simulated too until the USB protocol is ported;
    /// see `wire.rs`.
    pub fn simulated(ws: &Workspace, now: f64, others: &'o mut dyn Devices) -> RunResult<Self> {
        let mut modules = BTreeMap::new();
        for d in ws.devices.iter().filter(|d| d.class_name == CLASS_NAME) {
            let config = ModuleConfig::read(&ws.folder, &d.name)
                .map_err(|e| RunError::Device(format!("{}: {e}", d.name)))?;
            let product = Product::from_model(&config.model).ok_or_else(|| {
                RunError::Device(format!(
                    "{}: unknown theta model {:?}",
                    d.name, config.model
                ))
            })?;
            modules.insert(
                d.name.clone(),
                Entry {
                    module: Box::new(SimModule::new(product, SimSettings::default(), now)),
                    off_at_end: false,
                },
            );
        }
        Ok(ThetaDevices { modules, others })
    }

    /// No modules yet; add them with [`ThetaDevices::with_module`].
    pub fn new(others: &'o mut dyn Devices) -> Self {
        ThetaDevices {
            modules: BTreeMap::new(),
            others,
        }
    }

    /// Add a module by hand (tests, or modules found some other way).
    pub fn with_module(mut self, name: &str, module: Box<dyn Module>) -> Self {
        self.modules.insert(
            name.to_owned(),
            Entry {
                module,
                off_at_end: false,
            },
        );
        self
    }

    pub fn module_names(&self) -> impl Iterator<Item = &str> {
        self.modules.keys().map(String::as_str)
    }
}

/// `theta_<name>_<field>`, with anything but letters, digits and `_` made `_`.
pub fn variable(module: &str, field: &str) -> String {
    let clean: String = module
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("theta_{clean}_{field}")
}

fn err(name: &str, e: ModuleError) -> RunError {
    RunError::Device(format!("{name}: {e}"))
}

fn param_text(step: &Step, key: &str) -> Option<String> {
    let s = step.parameter(key)?.raw();
    (!s.trim().is_empty()).then_some(s)
}

fn param_number(step: &Step, key: &str) -> RunResult<Option<f64>> {
    match param_text(step, key) {
        None => Ok(None),
        Some(s) => parse_number(&s)
            .map(Some)
            .ok_or_else(|| RunError::Invalid(format!("{key} {s:?} is not a number"))),
    }
}

fn param_bool(step: &Step, key: &str) -> Option<bool> {
    match step.parameter(key)? {
        Value::Bool(b) => Some(*b),
        v => match v.raw().as_str() {
            "True" | "true" => Some(true),
            "False" | "false" => Some(false),
            _ => None,
        },
    }
}

fn whole(n: f64, what: &str) -> RunResult<u32> {
    if n.fract() != 0.0 || !(0.0..=f64::from(u32::MAX)).contains(&n) {
        return Err(RunError::Invalid(format!(
            "{what} {n} is not a whole number"
        )));
    }
    // Whole and in range, checked above.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(n as u32)
}

impl Devices for ThetaDevices<'_> {
    fn execute(&mut self, call: &DeviceCall<'_>, ctx: &mut Context<'_>) -> RunResult<()> {
        let Some(device) = call.device.filter(|d| d.class_name == CLASS_NAME) else {
            return self.others.execute(call, ctx);
        };
        let name = device.name.clone();
        let Some(entry) = self.modules.get_mut(&name) else {
            return Err(RunError::Device(format!(
                "{name} is not set up (no Configuration/{name}.config)"
            )));
        };
        let started = ctx.clock.now();
        let result = run_command(&name, entry, call.step, ctx);
        // As MM4 logs it: "[thetaTemp-1.Temperature.thetaTemp-1] Time to complete: 74 s."
        let took = (ctx.clock.now() - started).max(0.0);
        ctx.note(format!(
            "[{name}.{}.{name}] Time to complete: {took:.0} s.",
            call.step.command()
        ));
        let (status, error) = match &result {
            Ok(()) => ("ok".to_owned(), String::new()),
            Err(e) => ("error".to_owned(), e.to_string()),
        };
        ctx.vars.set(&variable(&name, "status"), status)?;
        ctx.vars.set(&variable(&name, "error"), error)?;
        result
    }

    fn finish(&mut self, ctx: &mut Context<'_>, outcome: &Outcome) {
        let why = match outcome {
            Outcome::Completed => "method ended",
            _ => "method ended with an error",
        };
        for (name, entry) in &mut self.modules {
            if entry.off_at_end {
                entry.off_at_end = false;
                let now = ctx.clock.now();
                match entry.module.temperature_off(now) {
                    Ok(()) => ctx.note(format!("{name}: temperature off ({why})")),
                    Err(e) => ctx.note(format!(
                        "{name}: could not switch temperature off at method end: {e}"
                    )),
                }
            }
        }
        self.others.finish(ctx, outcome);
    }
}

fn status(name: &str, entry: &mut Entry, ctx: &Context<'_>) -> RunResult<Status> {
    entry
        .module
        .status(ctx.clock.now())
        .map_err(|e| err(name, e))
}

/// Check the module every second until `done`, failing after `timeout_s`.
fn wait_until(
    name: &str,
    entry: &mut Entry,
    ctx: &mut Context<'_>,
    timeout_s: f64,
    what: &str,
    done: impl Fn(&Status) -> bool,
) -> RunResult<()> {
    let start = ctx.clock.now();
    loop {
        let s = status(name, entry, ctx)?;
        if done(&s) {
            return Ok(());
        }
        if ctx.clock.now() - start >= timeout_s {
            return Err(RunError::Device(format!(
                "{name} did not {what} within {timeout_s:.0} s."
            )));
        }
        ctx.clock.sleep(POLL_S);
    }
}

fn at_target(s: &Status) -> bool {
    s.target_c
        .is_some_and(|t| (s.block_c - t).abs() <= AT_TEMPERATURE_C)
}

fn run_command(name: &str, entry: &mut Entry, step: &Step, ctx: &mut Context<'_>) -> RunResult<()> {
    let product = entry.module.product().clone();
    let now = ctx.clock.now();
    match step.command() {
        "Temperature" => {
            let target = param_number(step, "_setpointC")?.ok_or_else(|| {
                RunError::Invalid("Temperature has no target (_setpointC)".into())
            })?;
            let mode = param_number(step, "_mode")?.unwrap_or(0.0);
            entry
                .module
                .set_temperature(now, target)
                .map_err(|e| err(name, e))?;
            entry.off_at_end = param_bool(step, "_offAtEnd").unwrap_or(true);
            let reach = |entry: &mut Entry, ctx: &mut Context<'_>| {
                wait_until(
                    name,
                    entry,
                    ctx,
                    REACH_TIMEOUT_S,
                    &format!("reach {target} °C"),
                    at_target,
                )
            };
            match mode {
                // Wait until at temperature.
                0.0 => reach(entry, ctx),
                // Reach the target, hold it, then continue.
                1.0 => {
                    reach(entry, ctx)?;
                    let hold = param_number(step, "_holdSeconds")?.unwrap_or(0.0);
                    if !(0.0..=MAX_SHAKE_SECONDS).contains(&hold) {
                        return Err(RunError::Invalid(format!(
                            "hold time {hold} s is out of range"
                        )));
                    }
                    ctx.clock.sleep(hold);
                    let s = status(name, entry, ctx)?;
                    if s.target_c.is_none() {
                        return Err(RunError::Device(format!(
                            "{name}: temperature control switched off during the hold."
                        )));
                    }
                    Ok(())
                }
                // Start and keep going.
                2.0 => Ok(()),
                m => Err(RunError::NotSupported(format!("Temperature mode {m}"))),
            }
        }
        "Temperature off" => {
            entry.off_at_end = false;
            entry.module.temperature_off(now).map_err(|e| err(name, e))
        }
        "Shake" => {
            let max = product.max_rpm.unwrap_or(0);
            let rpm = param_number(step, "_rpm")?
                .ok_or_else(|| RunError::Invalid("Shake has no speed (_rpm)".into()))?;
            let rpm = whole(rpm, "speed")?;
            if !(MIN_RPM..=max).contains(&rpm) {
                return Err(RunError::Device(format!(
                    "{name} can't shake at {rpm} rpm. Its range is {MIN_RPM}–{max} rpm."
                )));
            }
            let seconds = if param_bool(step, "_untilStopped").unwrap_or(false) {
                None
            } else {
                param_number(step, "_seconds")?
            };
            if let Some(s) = seconds {
                if !(1.0..=MAX_SHAKE_SECONDS).contains(&s) {
                    return Err(RunError::Device(
                        "A shake can run for 1 second to 48 hours.".into(),
                    ));
                }
            }
            let direction = match param_number(step, "_direction")?.unwrap_or(0.0) {
                0.0 => Direction::Clockwise,
                1.0 => Direction::CounterClockwise,
                2.0 => {
                    let switch = param_number(step, "_switchS")?.unwrap_or(0.0);
                    if switch < 1.0 {
                        return Err(RunError::Invalid(
                            "Switch every must be at least 1 s.".into(),
                        ));
                    }
                    Direction::Alternate {
                        switch_s: whole(switch.round(), "switch time")?,
                    }
                }
                d => return Err(RunError::NotSupported(format!("Shake direction {d}"))),
            };
            let ramp = param_number(step, "_rampS")?;
            if product.has_clamp() {
                let s = status(name, entry, ctx)?;
                if s.clamp != Clamp::Clamped {
                    return Err(RunError::Device(format!(
                        "{name}'s clamp is open. Add a Clamp step before shaking, or tick \
                         \"Don't check the clamp\" on the Shake step."
                    )));
                }
            }
            entry
                .module
                .start_shake(now, rpm, seconds, direction, ramp)
                .map_err(|e| err(name, e))?;
            let keep_going = param_bool(step, "_keepGoing").unwrap_or(false);
            if keep_going || seconds.is_none() {
                return Ok(());
            }
            let limit = seconds.unwrap_or(0.0) + 120.0;
            wait_until(name, entry, ctx, limit, "finish shaking", |s| {
                s.mix_state != "ramping" && s.mix_state != "running"
            })
        }
        "Wait" => {
            // Wait for whatever this module started: a timed shake and a target temperature.
            let s = status(name, entry, ctx)?;
            if let Some(left) = s.seconds_left {
                let limit = left + 120.0;
                wait_until(name, entry, ctx, limit, "finish shaking", |s| {
                    s.seconds_left.is_none()
                })?;
            }
            if s.target_c.is_some() {
                wait_until(
                    name,
                    entry,
                    ctx,
                    REACH_TIMEOUT_S,
                    "reach its target temperature",
                    at_target,
                )?;
            }
            Ok(())
        }
        "Stop" => {
            if product.can_shake() {
                entry.module.stop_shake(now).map_err(|e| err(name, e))?;
            }
            if product.can_heat() {
                entry
                    .module
                    .temperature_off(now)
                    .map_err(|e| err(name, e))?;
                entry.off_at_end = false;
            }
            Ok(())
        }
        "Make safe" => {
            if product.can_shake() {
                entry.module.home_and_lock(now).map_err(|e| err(name, e))?;
            }
            Ok(())
        }
        "Clamp" => entry
            .module
            .clamp(now, Clamp::Clamped)
            .map_err(|e| err(name, e)),
        "Unclamp" | "Release" => entry
            .module
            .clamp(now, Clamp::Released)
            .map_err(|e| err(name, e)),
        "Home" => entry.module.home_and_lock(now).map_err(|e| err(name, e)),
        "Read telemetry" => {
            let s = status(name, entry, ctx)?;
            write_telemetry(name, &product, &s, ctx)
        }
        "Smart shake" => Err(RunError::NotSupported(
            "Smart shake (needs the plug-in's labware and liquid tables)".into(),
        )),
        other => Err(RunError::NotSupported(format!(
            "theta ODM command {other:?}"
        ))),
    }
}

fn write_telemetry(
    name: &str,
    product: &Product,
    s: &Status,
    ctx: &mut Context<'_>,
) -> RunResult<()> {
    let mut set = |field: &str, value: String| ctx.vars.set(&variable(name, field), value);
    set("online", "yes".into())?;
    set("faults", s.faults.clone())?;
    if product.can_heat() {
        set("temp_c", format!("{:.1}", s.block_c))?;
        set("ambient_c", format!("{:.1}", s.ambient_c))?;
        set("temp_state", s.temp_state.into())?;
    }
    if product.can_shake() {
        set("rpm", s.rpm.to_string())?;
        set("mix_state", s.mix_state.into())?;
        set(
            "seconds_left",
            s.seconds_left
                .map(|v| format!("{v:.0}"))
                .unwrap_or_default(),
        )?;
        set(
            "clamp",
            match s.clamp {
                Clamp::Clamped => "clamped",
                Clamp::Released => "released",
            }
            .into(),
        )?;
    }
    Ok(())
}
