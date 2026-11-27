//! A theta module: what the driver asks of it, and a simulated one.

use crate::product::Product;

/// A failure reported by or about a module.
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleError(pub String);

impl std::fmt::Display for ModuleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub type ModuleResult<T> = Result<T, ModuleError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Clockwise,
    CounterClockwise,
    /// Switch direction every `switch_s` seconds.
    Alternate {
        switch_s: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clamp {
    Clamped,
    Released,
}

/// What a module reports, as the telemetry variables show it.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub block_c: f64,
    pub ambient_c: f64,
    /// `None` when temperature control is off.
    pub target_c: Option<f64>,
    /// `idle`, `heating` or `cooling`.
    pub temp_state: &'static str,
    pub rpm: u32,
    /// `idle`, `ramping`, `running` or `stopped-locked`.
    pub mix_state: &'static str,
    /// Seconds left on a timed shake.
    pub seconds_left: Option<f64>,
    pub clamp: Clamp,
    pub locked: bool,
    pub faults: String,
}

/// The operations the driver needs. Times are seconds on the run's clock.
pub trait Module {
    fn product(&self) -> &Product;
    fn status(&mut self, now: f64) -> ModuleResult<Status>;
    fn set_temperature(&mut self, now: f64, target_c: f64) -> ModuleResult<()>;
    fn temperature_off(&mut self, now: f64) -> ModuleResult<()>;
    /// `seconds: None` shakes until stopped.
    fn start_shake(
        &mut self,
        now: f64,
        rpm: u32,
        seconds: Option<f64>,
        direction: Direction,
        ramp_s: Option<f64>,
    ) -> ModuleResult<()>;
    fn stop_shake(&mut self, now: f64) -> ModuleResult<()>;
    fn clamp(&mut self, now: f64, clamp: Clamp) -> ModuleResult<()>;
    /// Return the platform to zero and lock it (ready for the gripper).
    fn home_and_lock(&mut self, now: f64) -> ModuleResult<()>;
}

/// How the simulated module behaves. The rates are fitted to our theta_bench
/// run of 19 Oct 2026 on a demo thetaTemp: 23 -> 50 °C plus a 30 s hold took
/// 74.9 s, and 50 -> 23 °C took 74.0 s.
#[derive(Debug, Clone)]
pub struct SimSettings {
    pub ambient_c: f64,
    pub heat_c_per_s: f64,
    pub cool_c_per_s: f64,
    /// Drift back to ambient with temperature control off (assumed).
    pub drift_c_per_s: f64,
    /// Default spin-up and spin-down time (assumed).
    pub ramp_s: f64,
}

impl Default for SimSettings {
    fn default() -> Self {
        SimSettings {
            ambient_c: 23.0,
            heat_c_per_s: 0.6,
            cool_c_per_s: 0.36,
            drift_c_per_s: 0.05,
            ramp_s: 5.0,
        }
    }
}

#[derive(Debug, Clone)]
struct Shake {
    rpm: u32,
    start: f64,
    ramp_s: f64,
    end: Option<f64>,
}

/// A module simulated on the run's clock.
#[derive(Debug, Clone)]
pub struct SimModule {
    product: Product,
    settings: SimSettings,
    /// Temperature at `at`.
    temp: f64,
    at: f64,
    target: Option<f64>,
    shake: Option<Shake>,
    clamp: Clamp,
    locked: bool,
}

impl SimModule {
    pub fn new(product: Product, settings: SimSettings, now: f64) -> Self {
        SimModule {
            product,
            temp: settings.ambient_c,
            settings,
            at: now,
            target: None,
            shake: None,
            clamp: Clamp::Released,
            locked: true,
        }
    }

    /// Move the temperature on to `now`.
    fn advance(&mut self, now: f64) {
        let dt = (now - self.at).max(0.0);
        let (goal, rate) = match self.target {
            Some(t) if t >= self.temp => (t, self.settings.heat_c_per_s),
            Some(t) => (t, self.settings.cool_c_per_s),
            None => (self.settings.ambient_c, self.settings.drift_c_per_s),
        };
        let step = rate * dt;
        self.temp = if (goal - self.temp).abs() <= step {
            goal
        } else {
            self.temp + step.copysign(goal - self.temp)
        };
        self.at = now;
        if let Some(s) = &self.shake {
            if s.end.is_some_and(|e| now >= e) {
                self.shake = None;
            }
        }
    }

    fn need(&self, ok: bool, what: &str) -> ModuleResult<()> {
        if ok {
            Ok(())
        } else {
            Err(ModuleError(format!(
                "{} is a {}, which can't {what}.",
                self.product.model,
                family_name(&self.product)
            )))
        }
    }
}

fn family_name(p: &Product) -> &'static str {
    match p.family {
        crate::product::Family::Temp => "thetaTemp",
        crate::product::Family::Shake => "thetaShake",
        crate::product::Family::ShakeHt => "thetaShake HT",
        crate::product::Family::Flex => "thetaFlex",
    }
}

impl Module for SimModule {
    fn product(&self) -> &Product {
        &self.product
    }

    fn status(&mut self, now: f64) -> ModuleResult<Status> {
        self.advance(now);
        let temp_state = match self.target {
            None => "idle",
            Some(t) if t >= self.temp => "heating",
            Some(_) => "cooling",
        };
        let (rpm, mix_state, seconds_left) = match &self.shake {
            None if self.locked => (0, "stopped-locked", None),
            None => (0, "idle", None),
            Some(s) => {
                let since = now - s.start;
                let state = if since < s.ramp_s {
                    "ramping"
                } else {
                    "running"
                };
                // Linear spin-up, for display only.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let rpm = if since < s.ramp_s && s.ramp_s > 0.0 {
                    (f64::from(s.rpm) * since / s.ramp_s) as u32
                } else {
                    s.rpm
                };
                (rpm, state, s.end.map(|e| (e - now).max(0.0)))
            }
        };
        Ok(Status {
            block_c: self.temp,
            ambient_c: self.settings.ambient_c,
            target_c: self.target,
            temp_state,
            rpm,
            mix_state,
            seconds_left,
            clamp: self.clamp,
            locked: self.locked && self.shake.is_none(),
            faults: "No faults".into(),
        })
    }

    fn set_temperature(&mut self, now: f64, target_c: f64) -> ModuleResult<()> {
        self.need(self.product.can_heat(), "control temperature")?;
        self.advance(now);
        self.target = Some(target_c);
        Ok(())
    }

    fn temperature_off(&mut self, now: f64) -> ModuleResult<()> {
        self.need(self.product.can_heat(), "switch temperature off")?;
        self.advance(now);
        self.target = None;
        Ok(())
    }

    fn start_shake(
        &mut self,
        now: f64,
        rpm: u32,
        seconds: Option<f64>,
        _direction: Direction,
        ramp_s: Option<f64>,
    ) -> ModuleResult<()> {
        self.need(self.product.can_shake(), "shake")?;
        self.advance(now);
        let ramp_s = ramp_s.unwrap_or(self.settings.ramp_s);
        self.locked = false;
        self.shake = Some(Shake {
            rpm,
            start: now,
            ramp_s,
            // A timed shake runs its time at speed, then spins down.
            end: seconds.map(|s| now + ramp_s + s + ramp_s),
        });
        Ok(())
    }

    fn stop_shake(&mut self, now: f64) -> ModuleResult<()> {
        self.advance(now);
        self.shake = None;
        Ok(())
    }

    fn clamp(&mut self, now: f64, clamp: Clamp) -> ModuleResult<()> {
        self.need(
            self.product.has_clamp(),
            if clamp == Clamp::Clamped {
                "clamp"
            } else {
                "unclamp"
            },
        )?;
        self.advance(now);
        self.clamp = clamp;
        Ok(())
    }

    fn home_and_lock(&mut self, now: f64) -> ModuleResult<()> {
        self.need(self.product.can_shake(), "home")?;
        self.advance(now);
        self.shake = None;
        self.locked = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> SimModule {
        let p = Product::from_model("thetaTemp").unwrap_or_else(|| Product {
            family: crate::product::Family::Temp,
            model: "thetaTemp".into(),
            max_rpm: None,
        });
        SimModule::new(p, SimSettings::default(), 0.0)
    }

    #[test]
    fn heats_and_cools_at_the_fitted_rates() -> ModuleResult<()> {
        let mut m = temp();
        m.set_temperature(0.0, 50.0)?;
        assert!((m.status(10.0)?.block_c - 29.0).abs() < 1e-9);
        assert_eq!(m.status(100.0)?.block_c, 50.0);
        m.set_temperature(100.0, 23.0)?;
        assert!((m.status(110.0)?.block_c - 46.4).abs() < 1e-9);
        assert_eq!(m.status(110.0)?.temp_state, "cooling");
        Ok(())
    }

    #[test]
    fn a_temp_module_cannot_shake() {
        let mut m = temp();
        assert!(m
            .start_shake(0.0, 1000, Some(10.0), Direction::Clockwise, None)
            .is_err());
    }
}
