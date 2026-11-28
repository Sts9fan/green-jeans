//! `gj run` and `gj run-all`: simulate methods.

use mm4_format::Workspace;
use mm4_runner::sim::{ScriptedHost, SimClock, SimDevices};
use mm4_runner::time::{format_timestamp, parse_timestamp};
use mm4_runner::{Clock, EventKind, Outcome, Report, Runner, Variables};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

type CliResult<T> = Result<T, Box<dyn std::error::Error>>;

#[derive(clap::Args)]
pub struct RunArgs {
    /// The method file (inside a workspace's Methods folder).
    method: PathBuf,
    #[command(flatten)]
    common: Common,
    /// Print the run log as JSON.
    #[arg(long)]
    json: bool,
    /// Run in real time: waits really wait, and pressing Return skips the
    /// wait in progress (prompts are still answered by --answer /
    /// --default-answer). Devices are still simulated.
    #[arg(long)]
    real_time: bool,
}

#[derive(clap::Args)]
pub struct RunAllArgs {
    #[arg(required = true)]
    folders: Vec<PathBuf>,
    #[command(flatten)]
    common: Common,
}

#[derive(clap::Args)]
struct Common {
    /// Answer a User Input prompt: VAR=VALUE (repeat a VAR to answer it again).
    #[arg(long = "answer", value_name = "VAR=VALUE")]
    answers: Vec<String>,
    /// Answer every other prompt with this.
    #[arg(long, value_name = "VALUE")]
    default_answer: Option<String>,
    /// Set a variable before the run: VAR=VALUE.
    #[arg(long = "set", value_name = "VAR=VALUE")]
    sets: Vec<String>,
    /// Make a device command set a variable: "COMMAND NAME:VAR=VALUE".
    #[arg(long = "device-sets", value_name = "COMMAND:VAR=VALUE")]
    device_sets: Vec<String>,
    /// Simulated start time, MM/dd/yyyy HH:mm:ss.
    #[arg(long, default_value = "01/05/2026 09:00:00")]
    start: String,
    /// Most steps to execute before giving up.
    #[arg(long, default_value_t = 1_000_000)]
    step_limit: u64,
}

fn pair(s: &str) -> CliResult<(String, String)> {
    let (k, v) = s
        .split_once('=')
        .ok_or_else(|| format!("{s:?} is not VAR=VALUE"))?;
    Ok((k.trim().to_owned(), v.to_owned()))
}

impl Common {
    fn host(&self) -> CliResult<ScriptedHost> {
        let mut host = ScriptedHost {
            default_answer: self.default_answer.clone(),
            ..ScriptedHost::default()
        };
        for a in &self.answers {
            let (k, v) = pair(a)?;
            host.answer(&k, &v);
        }
        Ok(host)
    }

    fn devices(&self) -> CliResult<SimDevices> {
        let mut devices = SimDevices::default();
        for d in &self.device_sets {
            let (command, assignment) = d
                .rsplit_once(':')
                .ok_or_else(|| format!("{d:?} is not COMMAND:VAR=VALUE"))?;
            devices
                .sets
                .entry(command.to_owned())
                .or_default()
                .push(pair(assignment)?);
        }
        Ok(devices)
    }

    fn vars(&self) -> CliResult<Variables> {
        let mut vars = Variables::default();
        for s in &self.sets {
            let (k, v) = pair(s)?;
            vars.set(&k, v)?;
        }
        Ok(vars)
    }

    fn clock(&self) -> CliResult<SimClock> {
        let t = parse_timestamp(&self.start)
            .ok_or_else(|| format!("--start {:?} is not MM/dd/yyyy HH:mm:ss", self.start))?;
        Ok(SimClock::starting_at(t))
    }

    fn simulate(
        &self,
        ws: &Workspace,
        name: &str,
        method: &mm4_format::Method,
    ) -> CliResult<(Report, SimDevices)> {
        let mut clock = self.clock()?;
        self.simulate_with(ws, name, method, &mut clock)
    }

    fn simulate_with(
        &self,
        ws: &Workspace,
        name: &str,
        method: &mm4_format::Method,
        clock: &mut dyn mm4_runner::run::Clock,
    ) -> CliResult<(Report, SimDevices)> {
        let mut host = self.host()?;
        let mut devices = self.devices()?;
        let report = {
            // theta ODM modules are simulated as modules; other devices only log.
            let mut theta = theta_odm::ThetaDevices::simulated(ws, clock.now(), &mut devices)?;
            let mut runner = Runner::new(ws, &mut theta, &mut host);
            runner.step_limit = self.step_limit;
            runner.run(name, method, self.vars()?, clock)
        };
        Ok((report, devices))
    }
}

/// The workspace folder holding a method file.
fn workspace_of(method: &Path) -> CliResult<PathBuf> {
    let full = std::fs::canonicalize(method).map_err(|e| format!("{}: {e}", method.display()))?;
    full.ancestors()
        .find(|d| d.join("Workspace.config").is_file())
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            format!(
                "{} is not inside a workspace (no Workspace.config above it)",
                method.display()
            )
            .into()
        })
}

pub fn run(args: &RunArgs) -> CliResult<ExitCode> {
    let folder = workspace_of(&args.method)?;
    let ws = Workspace::read(&folder)?;
    let full = std::fs::canonicalize(&args.method)?;
    let rel = full
        .strip_prefix(folder.join("Methods"))
        .unwrap_or(&full)
        .to_path_buf();
    let mf = ws
        .methods
        .iter()
        .find(|m| m.path == rel)
        .ok_or_else(|| format!("{} is not in {}'s Methods folder", rel.display(), ws.name))?;
    let method = mf.method.as_ref().map_err(|e| e.clone())?;
    let name = rel.to_string_lossy();
    let (report, start) = if args.real_time {
        // Each line typed (Return) skips the wait in progress.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            while std::io::stdin().read_line(&mut line).is_ok_and(|n| n > 0) {
                line.clear();
                if tx.send(()).is_err() {
                    break;
                }
            }
        });
        let mut clock = mm4_runner::realtime::RealClock::with_skips(rx);
        let start = mm4_runner::run::Clock::now(&clock);
        eprintln!("Running {name} in real time; Return skips a wait.");
        (
            args.common.simulate_with(&ws, &name, method, &mut clock)?.0,
            start,
        )
    } else {
        let start = args.common.clock()?.now();
        (args.common.simulate(&ws, &name, method)?.0, start)
    };

    if args.json {
        println!("{}", serde_json::to_string_pretty(&report.events)?);
    } else {
        print_log(&report, start, args.real_time);
    }
    Ok(if report.outcome == Outcome::Completed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn print_log(report: &Report, start: f64, real_time: bool) {
    for e in &report.events {
        let when = format_timestamp(start + e.at);
        let line = match &e.kind {
            EventKind::MethodStarted => format!("Process '{}' MethodStarted", e.method),
            EventKind::CommandStarted { position, command } => {
                format!("Process '{}'[{position}] '{command}'", e.method)
            }
            EventKind::CommandCompleted { .. } => continue,
            EventKind::Note { text } => format!("    {text}"),
            EventKind::Message { text } => format!("    message: {text}"),
            EventKind::Answer { var, value } => format!("    answer: {var} = {value}"),
            EventKind::Output { text } => format!("    output: {text}"),
            EventKind::MethodCompleted => format!("Process '{}' MethodCompleted", e.method),
            EventKind::MethodStopped { position } => {
                format!("Process '{}' stopped at step {position}", e.method)
            }
            EventKind::MethodAborted { position, message } => {
                format!(
                    "Process '{}' aborted at step {position}: {message}",
                    e.method
                )
            }
            EventKind::MethodFailed { position, error } => {
                format!("Process '{}' FAILED at step {position}: {error}", e.method)
            }
        };
        println!("{when}  {line}");
    }
    let secs = report.events.last().map(|e| e.at).unwrap_or(0.0);
    println!(
        "\n{} after {} steps, {} {}",
        outcome_text(&report.outcome),
        report.steps_executed,
        duration(secs),
        if real_time {
            "(real time)"
        } else {
            "simulated"
        }
    );
}

fn outcome_text(o: &Outcome) -> String {
    match o {
        Outcome::Completed => "Completed".into(),
        Outcome::Stopped { position } => format!("Stopped at step {position}"),
        Outcome::Aborted { position, message } => format!("Aborted at step {position}: {message}"),
        Outcome::Failed { position, error } => format!("Failed at step {position}: {error}"),
    }
}

fn duration(secs: f64) -> String {
    // Display only; sub-second precision isn't needed.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let s = secs.max(0.0).round() as u64;
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

pub fn run_all(args: &RunAllArgs) -> CliResult<ExitCode> {
    let mut folders = Vec::new();
    for f in &args.folders {
        crate::find_workspaces(f, 0, &mut folders)?;
    }
    let mut reasons: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let (mut total, mut completed) = (0usize, 0usize);
    for folder in folders {
        let ws = Workspace::read(&folder)?;
        for mf in ws.methods.iter().filter(|m| !m.archived) {
            let Ok(method) = &mf.method else { continue };
            if method.sub_method_only {
                continue;
            }
            total += 1;
            let name = format!("{}/{}", ws.name, mf.path.display());
            let (report, _) = args
                .common
                .simulate(&ws, &mf.path.to_string_lossy(), method)?;
            match report.outcome {
                Outcome::Completed | Outcome::Stopped { .. } | Outcome::Aborted { .. } => {
                    completed += 1;
                    println!("ran   {name} ({} steps)", report.steps_executed);
                }
                Outcome::Failed { position, error } => {
                    println!("FAIL  {name} at step {position}: {error}");
                    reasons.entry(kind_of(&error)).or_default().push(name);
                }
            }
        }
    }
    println!("\n{completed} of {total} methods ran to the end in simulation.");
    for (why, names) in &reasons {
        println!("  {} x {why}", names.len());
    }
    Ok(ExitCode::SUCCESS)
}

/// Group failures by their kind, without the details.
fn kind_of(error: &str) -> String {
    if let Some(rest) = error.strip_prefix("not supported yet: ") {
        return format!("not supported yet: {rest}");
    }
    if error.starts_with("Can not find a method variable called") {
        return "a variable is used before it is set".into();
    }
    if error.starts_with("no answer for") {
        return "a prompt needs an answer".into();
    }
    error.split(':').next().unwrap_or(error).to_owned()
}
