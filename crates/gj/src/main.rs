//! `gj`: look at MM4 methods and workspaces from the command line.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod checks;
mod compat;
mod lynx_edit;
mod recipe;
mod remote;
mod simulate;

use clap::{Parser, Subcommand};
use mm4_format::{Method, Workspace};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "gj",
    version,
    about = "Inspect and check Method Manager 4 methods and workspaces"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show a method's steps.
    Method {
        file: PathBuf,
        /// Print the whole method as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show a workspace: devices, worktables and methods.
    Workspace { folder: PathBuf },
    /// Read every workspace below these folders and report anything that fails.
    Check {
        #[arg(required = true)]
        folders: Vec<PathBuf>,
    },
    /// Simulate a method: devices only log, time is virtual.
    Run(simulate::RunArgs),
    /// Simulate every current method below these folders and summarise.
    RunAll(simulate::RunAllArgs),
    /// Write MM4 methods that check the runner's assumptions.
    MakeChecks(checks::Args),
    /// Check a method against a workspace's instrument configuration, and fix a copy.
    Compat(compat::Args),
    /// Check every method of one workspace against another, in one go.
    CompatAll(compat::AllArgs),
    /// Compare two instrument configurations (e.g. two Lynx.config files).
    ConfigDiff(compat::DiffArgs),
    /// Look after a workspace's Lynx configuration (show, check).
    Lynx(compat::LynxArgs),
    /// Put gj's workspace copies into MM4's Workspaces folder (never touches your own).
    Deploy(lynx_edit::DeployArgs),
    /// Write a method as a plain-text recipe (to edit, review, keep in git).
    Export(recipe::ExportArgs),
    /// Build a method from a recipe.
    Build(recipe::BuildArgs),
    /// Move a method's steps from one head to another (e.g. 96ST to 96SV).
    UseTool(recipe::UseToolArgs),
    /// Talk to a running MM4 (its TCP server on): state, variables, start/stop methods.
    Remote(remote::Args),
    /// Run the Green Jeans MCP server on stdin/stdout, for agents.
    Mcp,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("gj: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode, Box<dyn std::error::Error>> {
    match cli.command {
        Command::Method { file, json } => {
            let method = Method::read(&file)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&method)?);
            } else {
                print_method(&method);
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Workspace { folder } => {
            let ws = Workspace::read(&folder)?;
            print_workspace(&ws);
            Ok(ExitCode::SUCCESS)
        }
        Command::Check { folders } => check(&folders),
        Command::Run(args) => simulate::run(&args),
        Command::RunAll(args) => simulate::run_all(&args),
        Command::MakeChecks(args) => checks::make(&args),
        Command::Compat(args) => compat::run(&args),
        Command::ConfigDiff(args) => compat::diff(&args),
        Command::CompatAll(args) => compat::all(&args),
        Command::Lynx(args) => compat::lynx(&args),
        Command::Deploy(args) => lynx_edit::deploy(&args),
        Command::Export(args) => recipe::export(&args),
        Command::Build(args) => recipe::build(&args),
        Command::UseTool(args) => recipe::use_tool(&args),
        Command::Remote(args) => remote::run(&args),
        Command::Mcp => {
            gj_mcp::serve()?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn print_method(m: &Method) {
    if !m.description.is_empty() {
        println!("{}", m.description);
    }
    println!(
        "{} steps{}",
        m.steps.len(),
        if m.sub_method_only {
            " (sub-method only)"
        } else {
            ""
        }
    );
    println!(
        "Remote start: {}",
        if m.user_permission {
            "allowed (User Permission Level set)"
        } else {
            "not allowed (User Permission Level not set)"
        }
    );
    let mut depth = 0usize;
    for (i, step) in m.steps.iter().enumerate() {
        let cmd = step.command();
        if matches!(
            cmd,
            "End If" | "Else" | "Else If" | "Loop Until" | "End Section"
        ) {
            depth = depth.saturating_sub(1);
        }
        let device = step
            .device_label()
            .map(|d| format!(" [{d}]"))
            .unwrap_or_default();
        let off = if step.enabled { "" } else { " (disabled)" };
        let params = step.parameters.iter().filter(|p| p.key != "VID").count();
        println!(
            "{:>4}  {}{cmd}{device}{off}  ({params} parameters)",
            i + 1,
            "  ".repeat(depth.min(20))
        );
        if matches!(cmd, "If" | "Else" | "Else If" | "Begin Loop" | "Section") {
            depth += 1;
        }
    }
}

fn print_workspace(ws: &Workspace) {
    println!("Workspace {} ({})", ws.name, ws.folder.display());
    println!("\nDevices ({}):", ws.devices.len());
    for d in &ws.devices {
        println!("  {:<28} {}", d.name, d.class_name);
    }
    for wt in &ws.worktables {
        println!("\nWorktable {}: {} locations", wt.name, wt.locations.len());
    }
    println!(
        "\n{} variables, {} settings",
        ws.variables.len(),
        ws.settings.len()
    );
    let current: Vec<_> = ws.methods.iter().filter(|m| !m.archived).collect();
    println!(
        "\nMethods ({} current, {} archived):",
        current.len(),
        ws.methods.len() - current.len()
    );
    for m in current {
        match &m.method {
            Ok(method) => println!("  {:<50} {} steps", m.path.display(), method.steps.len()),
            Err(e) => println!("  {:<50} ERROR {e}", m.path.display()),
        }
    }
}

fn check(folders: &[PathBuf]) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let mut workspaces = Vec::new();
    for f in folders {
        find_workspaces(f, 0, &mut workspaces)?;
    }
    let mut failures = 0usize;
    let (mut methods, mut steps, mut unknown_devices) = (0usize, 0usize, 0usize);
    let mut commands: BTreeMap<String, usize> = BTreeMap::new();
    for folder in &workspaces {
        let ws = match Workspace::read(folder) {
            Ok(ws) => ws,
            Err(e) => {
                failures += 1;
                println!("FAIL workspace {}: {e}", folder.display());
                continue;
            }
        };
        for mf in &ws.methods {
            match &mf.method {
                Ok(m) => {
                    methods += 1;
                    steps += m.steps.len();
                    for s in &m.steps {
                        *commands.entry(s.command_name.clone()).or_default() += 1;
                        if ws.device(&s.device_id).is_none() {
                            unknown_devices += 1;
                        }
                    }
                }
                Err(e) => {
                    failures += 1;
                    println!(
                        "FAIL {}: {e}",
                        folder.join("Methods").join(&mf.path).display()
                    );
                }
            }
        }
        println!(
            "ok   {}: {} devices, {} worktables, {} methods",
            ws.name,
            ws.devices.len(),
            ws.worktables.len(),
            ws.methods.len()
        );
    }
    println!(
        "\n{} workspaces, {methods} methods, {steps} steps, {} distinct commands, {failures} failures",
        workspaces.len(),
        commands.len()
    );
    if unknown_devices > 0 {
        println!("{unknown_devices} steps name a device that isn't in their workspace's Workspace.config");
    }
    Ok(if failures == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Folders holding a `Workspace.config`, searched a few levels down.
pub(crate) fn find_workspaces(
    dir: &Path,
    depth: usize,
    out: &mut Vec<PathBuf>,
) -> std::io::Result<()> {
    if dir.join("Workspace.config").is_file() {
        out.push(dir.to_path_buf());
        return Ok(());
    }
    if depth >= 6 {
        return Ok(());
    }
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    entries.sort();
    for e in entries {
        find_workspaces(&e, depth + 1, out)?;
    }
    Ok(())
}
