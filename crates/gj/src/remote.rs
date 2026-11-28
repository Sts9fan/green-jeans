//! `gj remote`: talk to a running MM4 through its remote API (MM4's TCP
//! server must be switched on). Reading is free; anything that starts,
//! stops or changes something needs `--yes` and MM4's remote password from
//! GJ_MM4_PASSWORD (or `--password-stdin`); it's never stored.

use mm4_remote::{AppState, Client, LastResult, MethodState, Notification, Reply};
use std::process::ExitCode;
use std::time::{Duration, Instant};

type CliResult<T> = Result<T, Box<dyn std::error::Error>>;

#[derive(clap::Args)]
pub struct Args {
    /// The PC running MM4 (or set GJ_MM4_HOST).
    #[arg(long, env = "GJ_MM4_HOST")]
    host: String,
    /// MM4's server port.
    #[arg(long, default_value_t = mm4_remote::DEFAULT_PORT)]
    port: u16,
    /// Read the remote password from the first line of stdin instead of GJ_MM4_PASSWORD.
    #[arg(long)]
    password_stdin: bool,
    /// Confirm a command that starts, stops or changes something.
    #[arg(long, global = true)]
    yes: bool,
    #[command(subcommand)]
    command: RemoteCommand,
}

#[derive(clap::Subcommand)]
enum RemoteCommand {
    /// MM4's state: workspace, worktables, mode, devices, running method.
    State,
    /// The last method's result.
    Last,
    /// Read a variable.
    Get { variable: String },
    /// Read an input (Active/Inactive).
    Input { name: String },
    /// Ask about a worktable location, plate (by label) or barcode.
    Query {
        /// Full worktable name, e.g. Lynx.Left.
        worktable: String,
        #[arg(long, conflicts_with_all = ["plate", "barcode"])]
        location: Option<String>,
        #[arg(long, conflicts_with = "barcode")]
        plate: Option<String>,
        #[arg(long)]
        barcode: Option<String>,
    },
    /// Set a variable (needs --yes and the password).
    Set { variable: String, value: String },
    /// Start a method — the instrument moves (needs --yes and the password).
    /// Its "User Permission Level" flag must be set.
    Start {
        /// The method, as MM4 names it.
        method: String,
        /// Then follow it until it ends, printing its progress.
        #[arg(long)]
        follow: bool,
        /// Port to receive MM4's notifications on while following (0: any).
        #[arg(long, default_value_t = 0)]
        listen_port: u16,
    },
    /// Stop every running method (needs --yes and the password).
    Stop,
    /// Clear MM4's errors (needs --yes and the password).
    ClearErrors,
    /// Print MM4's notifications (method ends, watched variables) until Ctrl-C.
    Watch {
        /// Variables to watch too.
        #[arg(long = "var")]
        vars: Vec<String>,
        #[arg(long, default_value_t = 0)]
        listen_port: u16,
    },
}

fn password(a: &Args) -> CliResult<String> {
    if a.password_stdin {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        return Ok(line.trim_end_matches(['\r', '\n']).to_owned());
    }
    std::env::var("GJ_MM4_PASSWORD").map_err(|_| {
        "set GJ_MM4_PASSWORD to MM4's remote password (or use --password-stdin)".into()
    })
}

fn need_yes(a: &Args, what: &str) -> CliResult<()> {
    if a.yes {
        Ok(())
    } else {
        Err(format!("{what}: add --yes to confirm").into())
    }
}

fn show_state(r: &Reply) {
    println!(
        "Workspace:  {}",
        if r.item.is_empty() { "(none)" } else { &r.item }
    );
    if !r.result.is_empty() {
        println!("Worktables: {}", r.result);
    }
    let flags = r.app.describe();
    println!(
        "MM4:        {}",
        if flags.is_empty() {
            "idle".to_owned()
        } else {
            flags.join(", ")
        }
    );
    if r.app.has(AppState::SIMULATION_MODE) {
        println!("            (Test mode: MM4 won't run methods on the hardware)");
    }
}

fn method_line(r: &Reply) -> String {
    let state = match r.method_state {
        MethodState::NoActiveMethod => "no method running",
        MethodState::Busy => "running",
        MethodState::Paused => "paused",
        MethodState::ErrorPaused => "PAUSED ON AN ERROR",
        MethodState::Unknown => "unknown",
    };
    if r.result.is_empty() {
        state.to_owned()
    } else {
        format!(
            "{state}: {}",
            r.result.replace('|', " | ").replace(';', "; ")
        )
    }
}

pub fn run(a: &Args) -> CliResult<ExitCode> {
    let mut c = Client::new(&a.host, a.port)?;
    let change = |a: &Args, c: &mut Client, what: &str| -> CliResult<()> {
        need_yes(a, what)?;
        c.password = Some(password(a)?);
        Ok(())
    };
    match &a.command {
        RemoteCommand::State => {
            show_state(&c.application_state()?);
            println!("Method:     {}", method_line(&c.method_state()?));
        }
        RemoteCommand::Last => {
            let r = c.last_method_result()?;
            let how = match r.last_result {
                LastResult::None => "no method has run",
                LastResult::Success => "completed",
                LastResult::Interrupted => "interrupted",
                LastResult::Error => "ended with an error",
            };
            println!(
                "{how}{}",
                if r.result.is_empty() {
                    String::new()
                } else {
                    format!(": {}", r.result)
                }
            );
        }
        RemoteCommand::Get { variable } => println!("{}", c.get_variable(variable)?),
        RemoteCommand::Input { name } => println!("{}", c.get_input(name)?),
        RemoteCommand::Query {
            worktable,
            location,
            plate,
            barcode,
        } => {
            let out = match (location, plate, barcode) {
                (Some(l), _, _) => c.query_location(worktable, l)?,
                (_, Some(p), _) => c.query_plate(worktable, p)?,
                (_, _, Some(b)) => c.query_barcode(worktable, b)?,
                _ => return Err("give --location, --plate or --barcode".into()),
            };
            println!("{out}");
        }
        RemoteCommand::Set { variable, value } => {
            change(a, &mut c, &format!("set {variable} = {value} in MM4"))?;
            c.set_variable(variable, value)?;
            println!("{variable} = {value}");
        }
        RemoteCommand::Stop => {
            change(a, &mut c, "stop every running method")?;
            c.stop_method()?;
            println!("Stopped.");
        }
        RemoteCommand::ClearErrors => {
            change(a, &mut c, "clear MM4's errors")?;
            c.clear_errors()?;
            println!("Errors cleared.");
        }
        RemoteCommand::Start {
            method,
            follow,
            listen_port,
        } => {
            change(
                a,
                &mut c,
                &format!("start {method:?} on the instrument (it will move)"),
            )?;
            let s = c.application_state()?;
            show_state(&s);
            let notes = if *follow {
                let (port, rx) = mm4_remote::listen(*listen_port)?;
                c.watch_methods(port, true)?;
                Some((port, rx))
            } else {
                None
            };
            c.start_method(method)?;
            println!("Started {method}.");
            let Some((port, rx)) = notes else {
                return Ok(ExitCode::SUCCESS);
            };
            let ok = follow_method(&c, method, &rx);
            let _ = c.watch_methods(port, false);
            return Ok(if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            });
        }
        RemoteCommand::Watch { vars, listen_port } => {
            let (port, rx) = mm4_remote::listen(*listen_port)?;
            c.watch_methods(port, true)?;
            for v in vars {
                c.watch_variable(v, port, true)?;
            }
            println!("Listening on port {port} for MM4's notifications (Ctrl-C to stop)…");
            for n in rx {
                println!("{}", describe(&n));
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn describe(n: &Notification) -> String {
    match n {
        Notification::MethodComplete { method, failed } => {
            format!(
                "{method}: {}",
                if *failed {
                    "ended with an ERROR"
                } else {
                    "completed"
                }
            )
        }
        Notification::VariableChanged { name, value } => format!("{name} = {value}"),
        Notification::InitializationComplete { failed, detail } => {
            format!(
                "initialization {}{detail}",
                if *failed { "FAILED: " } else { "complete " }
            )
        }
        Notification::ConnectionComplete { failed, detail } => {
            format!(
                "connection {}{detail}",
                if *failed { "FAILED: " } else { "complete " }
            )
        }
        Notification::Other(j) => format!("notification: {j}"),
    }
}

/// Print progress until MM4 says the method ended (notification, or the
/// state poll finding nothing running). True when it completed cleanly.
fn follow_method(c: &Client, method: &str, rx: &std::sync::mpsc::Receiver<Notification>) -> bool {
    let mut last = String::new();
    let started = Instant::now();
    loop {
        if let Ok(n) = rx.recv_timeout(Duration::from_secs(2)) {
            println!("{}", describe(&n));
            if let Notification::MethodComplete { failed, .. } = n {
                return !failed;
            }
        }
        match c.method_state() {
            Ok(r) => {
                let line = method_line(&r);
                if line != last {
                    println!("[{:>5}s] {line}", started.elapsed().as_secs());
                    last = line;
                }
                if r.method_state == MethodState::NoActiveMethod && started.elapsed().as_secs() > 3
                {
                    return match c.last_method_result() {
                        Ok(r) => {
                            println!("{method}: last result {:?}", r.last_result);
                            r.last_result == LastResult::Success
                        }
                        Err(e) => {
                            eprintln!("{e}");
                            false
                        }
                    };
                }
            }
            Err(e) => eprintln!("(state check failed: {e})"),
        }
    }
}
