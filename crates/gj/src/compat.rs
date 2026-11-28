//! `gj compat`: does a method fit a workspace's instrument configuration?
//! Lists every mismatch, and with `--fix` writes a corrected copy.

use mm4_format::catalog::CommandCatalog;
use mm4_format::compat::{self, Finding, Level};
use mm4_format::instrument::Instrument;
use mm4_format::{Method, Workspace};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

type CliResult<T> = Result<T, Box<dyn std::error::Error>>;

#[derive(clap::Args)]
pub struct Args {
    /// The method file to check.
    method: PathBuf,
    /// The workspace to check it against (default: the one it is in).
    #[arg(long)]
    workspace: Option<PathBuf>,
    /// Workspaces whose methods tell which commands belong to which kind of
    /// device (default: every workspace next to the target).
    #[arg(long = "learn-from")]
    learn_from: Vec<PathBuf>,
    /// Write a fixed copy of the method here (the original is never changed).
    #[arg(long)]
    fix: Option<PathBuf>,
    /// Use this workspace device for steps on a missing one: OLD-ID=NAME-OR-ID.
    #[arg(long = "device", value_name = "OLD=NEW")]
    devices: Vec<String>,
    /// Replace a name (location, profile, labware…) everywhere: OLD=NEW.
    #[arg(long = "rename", value_name = "OLD=NEW")]
    renames: Vec<String>,
    /// Use a labware type this workspace defines for a missing one:
    /// OLD-TYPE=NEW-TYPE (e.g. "Waste=Tip Waste").
    #[arg(long = "labware", value_name = "OLD=NEW")]
    labware: Vec<String>,
    /// MM4's ProgramData folder(s) with shared lists such as
    /// DDX.TipboxType.config and DDX.TipType.config.
    #[arg(long = "program-data")]
    program_data: Vec<PathBuf>,
    /// Show notes too (things not checked).
    #[arg(long)]
    all: bool,
    /// Print the findings as JSON.
    #[arg(long)]
    json: bool,
}

fn workspace_of(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path)
        .ok()?
        .ancestors()
        .find(|d| d.join("Workspace.config").is_file())
        .map(Path::to_path_buf)
}

fn pair(s: &str) -> CliResult<(String, String)> {
    let (a, b) = s
        .split_once('=')
        .ok_or_else(|| format!("{s:?} is not OLD=NEW"))?;
    Ok((a.trim().to_owned(), b.trim().to_owned()))
}

pub fn run(args: &Args) -> CliResult<ExitCode> {
    let method = Method::read(&args.method)?;
    let folder = match &args.workspace {
        Some(w) => w.clone(),
        None => workspace_of(&args.method)
            .ok_or("the method isn't inside a workspace; pass --workspace")?,
    };
    let ws = Workspace::read(&folder)?;
    let (inst, problems) = Instrument::read_auto(&ws, &args.program_data);

    let sources = if args.learn_from.is_empty() {
        vec![folder
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| folder.clone())]
    } else {
        args.learn_from.clone()
    };
    let mut folders = Vec::new();
    for s in &sources {
        crate::find_workspaces(s, 0, &mut folders)?;
    }
    let learned: Vec<Workspace> = folders
        .iter()
        .filter_map(|f| Workspace::read(f).ok())
        .collect();
    let catalog = CommandCatalog::from_workspaces(&learned);
    let templates = mm4_format::templates::Templates::learn(&learned);

    let mut findings = compat::check(&method, &ws, &inst, &catalog);
    findings.extend(compat::unusual_parameters(&method, &ws, &templates));
    if args.json {
        println!("{}", serde_json::to_string_pretty(&findings)?);
    } else {
        println!(
            "{} against workspace {} ({} devices, {} worktables; command ids from {} workspaces)",
            args.method
                .file_name()
                .map(|f| f.to_string_lossy())
                .unwrap_or_default(),
            ws.name,
            ws.devices.len(),
            ws.worktables.len(),
            learned.len()
        );
        for p in &problems {
            println!("  could not read {p}");
        }
        print_findings(&findings, args.all);
    }

    if let Some(out) = &args.fix {
        let mut fixes = compat::automatic_fixes(&method, &ws, &catalog);
        for d in &args.devices {
            let (old, new) = pair(d)?;
            let target = ws
                .devices
                .iter()
                .find(|x| x.name == new || x.id.eq_ignore_ascii_case(&new))
                .ok_or_else(|| format!("no device {new:?} in workspace {}", ws.name))?;
            fixes.devices.retain(|(o, _)| !o.eq_ignore_ascii_case(&old));
            fixes.devices.push((old, target.id.clone()));
        }
        for r in &args.renames {
            fixes.renames.push(pair(r)?);
        }
        for l in &args.labware {
            let (old, new) = pair(l)?;
            if !inst.labware.iter().any(|d| d.name == new) {
                return Err(
                    format!("--labware: {new:?} is not a labware type defined here").into(),
                );
            }
            fixes.labware.push((old, new));
        }
        let (fixed, changes) = compat::apply(&method, &inst, &fixes);
        if out.exists()
            && std::fs::canonicalize(out).ok() == std::fs::canonicalize(&args.method).ok()
        {
            return Err("--fix would overwrite the original; give a new file name".into());
        }
        std::fs::write(out, fixed.to_bytes())?;
        println!(
            "\nWrote {} with {} change(s):",
            out.display(),
            changes.len()
        );
        for c in &changes {
            println!("  {c}");
        }
        let after = compat::check(&fixed, &ws, &inst, &catalog);
        let left = after.iter().filter(|f| f.level != Level::Note).count();
        println!("\nAfter fixing, {left} problem(s) remain:");
        print_findings(&after, false);
    }

    let errors = findings.iter().filter(|f| f.level == Level::Error).count();
    Ok(if errors == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn print_findings(findings: &[Finding], all: bool) {
    print_findings_as(findings, all, "layout");
}

fn print_findings_as(findings: &[Finding], all: bool, unplaced: &str) {
    let count = |l| findings.iter().filter(|f| f.level == l).count();
    println!(
        "  {} error(s), {} warning(s), {} note(s)",
        count(Level::Error),
        count(Level::Warning),
        count(Level::Note)
    );
    // The same problem on many steps is shown once, with the step numbers.
    let mut groups: Vec<(&Finding, Vec<Option<usize>>)> = Vec::new();
    for f in findings.iter().filter(|f| all || f.level != Level::Note) {
        let same = |g: &&mut (&Finding, Vec<Option<usize>>)| {
            g.0.level == f.level
                && g.0.what == f.what
                && g.0.name == f.name
                && g.0.step.is_some() == f.step.is_some()
        };
        match groups.iter_mut().find(same) {
            Some(g) => g.1.push(f.step),
            None => groups.push((f, vec![f.step])),
        }
    }
    for (f, steps) in groups {
        let level = match f.level {
            Level::Error => "ERROR",
            Level::Warning => "warn ",
            Level::Note => "note ",
        };
        let at = match steps.as_slice() {
            [None] | [] => unplaced.to_owned(),
            [Some(s)] => format!("step {s}"),
            many => {
                let nums: Vec<String> = many.iter().flatten().map(usize::to_string).collect();
                format!("{} steps ({})", nums.len(), nums.join(", "))
            }
        };
        println!("  {level} {at}");
        println!("        {}: {}", f.what, f.message);
        if !f.available.is_empty() && f.level != Level::Note {
            let mut list = f.available.clone();
            let more = list.len().saturating_sub(12);
            list.truncate(12);
            let tail = if more > 0 {
                format!(", +{more} more")
            } else {
                String::new()
            };
            println!("        available: {}{tail}", list.join(", "));
        }
    }
}

#[derive(clap::Args)]
pub struct DiffArgs {
    /// A device config file (e.g. Lynx.config) or a workspace folder.
    first: PathBuf,
    /// The config file or workspace to compare it with.
    second: PathBuf,
    /// The device whose config to compare when given workspace folders.
    #[arg(long, default_value = "Lynx")]
    device: String,
}

fn config_path(p: &Path, device: &str) -> PathBuf {
    if p.is_dir() {
        p.join("Configuration").join(format!("{device}.config"))
    } else {
        p.to_path_buf()
    }
}

/// `gj config-diff`: what differs between two instrument configurations.
pub fn diff(args: &DiffArgs) -> CliResult<ExitCode> {
    use mm4_format::instrument::{diff_components, read_device_config, ConfigDiff};
    let (a, b) = (
        config_path(&args.first, &args.device),
        config_path(&args.second, &args.device),
    );
    let first = read_device_config(&a).map_err(|e| format!("{}: {e}", a.display()))?;
    let second = read_device_config(&b).map_err(|e| format!("{}: {e}", b.display()))?;
    let diffs = diff_components(&first, &second);
    println!("1: {}\n2: {}\n", a.display(), b.display());
    let names = |cs: &[mm4_format::instrument::Component]| {
        cs.iter()
            .map(|c| format!("{} {}", c.kind, c.name))
            .collect::<Vec<_>>()
            .join(", ")
    };
    println!("components in 1: {}", names(&first));
    println!("components in 2: {}\n", names(&second));
    if diffs.is_empty() {
        println!("No differences.");
        return Ok(ExitCode::SUCCESS);
    }
    let mut structural = 0;
    for d in &diffs {
        match d {
            ConfigDiff::OnlyFirst(c) => {
                structural += 1;
                println!(
                    "ONLY IN 1  {} {}  (methods using it won't find it in 2)",
                    c.kind, c.name
                );
            }
            ConfigDiff::OnlySecond(c) => {
                structural += 1;
                println!("ONLY IN 2  {} {}", c.kind, c.name);
            }
            ConfigDiff::Setting {
                kind,
                name,
                setting,
                first,
                second,
            } => {
                let show = |v: &Option<String>| match v {
                    None => "(not set)".to_owned(),
                    Some(s) if s.is_empty() => "(empty)".to_owned(),
                    Some(s) => s.clone(),
                };
                println!(
                    "{kind} {name}: {setting}  1: {}  2: {}",
                    show(first),
                    show(second)
                );
            }
        }
    }
    println!(
        "\n{} difference(s): {structural} component(s) missing on one side, {} setting(s) different",
        diffs.len(),
        diffs.len() - structural
    );
    Ok(ExitCode::SUCCESS)
}

#[derive(clap::Args)]
pub struct LynxArgs {
    #[command(subcommand)]
    command: LynxCommand,
}

#[derive(clap::Subcommand)]
enum LynxCommand {
    /// Check a workspace's Lynx configuration for problems.
    Check {
        workspace: PathBuf,
        /// The device whose config to check.
        #[arg(long, default_value = "Lynx")]
        device: String,
    },
    /// Copy a workspace and add tools (heads) to the copy from another config.
    AddTool(crate::lynx_edit::AddToolArgs),
    /// Bring labware or tip definitions into a gj workspace copy.
    AddLabware(crate::lynx_edit::AddLabwareArgs),
    /// Change settings of one component (`--set Tag=Value`, repeatable).
    /// A gj copy is changed in place; anything else needs --out.
    Set {
        workspace: PathBuf,
        /// The component (tool, axis, …) by name.
        #[arg(long)]
        component: String,
        #[arg(long = "set", required = true)]
        set: Vec<String>,
        #[arg(long, default_value = "Lynx")]
        device: String,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Remove one component. A gj copy is changed in place; anything else needs --out.
    Remove {
        workspace: PathBuf,
        #[arg(long)]
        component: String,
        #[arg(long, default_value = "Lynx")]
        device: String,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Show what a workspace's Lynx configuration defines.
    Show {
        workspace: PathBuf,
        #[arg(long, default_value = "Lynx")]
        device: String,
        /// MM4's ProgramData folder(s) with shared lists such as
        /// DDX.TipboxType.config and DDX.TipType.config.
        #[arg(long = "program-data")]
        program_data: Vec<PathBuf>,
    },
}

/// `gj lynx`: look after a workspace's Lynx configuration.
pub fn lynx(args: &LynxArgs) -> CliResult<ExitCode> {
    match &args.command {
        LynxCommand::AddTool(a) => crate::lynx_edit::add_tool(a),
        LynxCommand::AddLabware(a) => crate::lynx_edit::add_labware(a),
        LynxCommand::Set {
            workspace,
            component,
            set,
            device,
            out,
        } => {
            let changes: Vec<(String, String)> = set
                .iter()
                .map(|s| {
                    s.split_once('=')
                        .map(|(a, b)| (a.trim().to_owned(), b.to_owned()))
                        .ok_or_else(|| format!("--set {s:?}: give Tag=Value"))
                })
                .collect::<Result<_, _>>()?;
            let lines = mm4_format::edit::change_component(
                workspace,
                device,
                component,
                &changes,
                out.as_deref(),
            )
            .map_err(|e| e.to_string())?;
            for l in lines {
                println!("{l}");
            }
            Ok(ExitCode::SUCCESS)
        }
        LynxCommand::Remove {
            workspace,
            component,
            device,
            out,
        } => {
            let lines =
                mm4_format::edit::remove_component(workspace, device, component, out.as_deref())
                    .map_err(|e| e.to_string())?;
            for l in lines {
                println!("{l}");
            }
            Ok(ExitCode::SUCCESS)
        }
        LynxCommand::Check { workspace, device } => {
            let ws = Workspace::read(workspace)?;
            let findings = compat::check_device_config(&ws, device);
            println!("{device}.config in workspace {}", ws.name);
            print_findings_as(&findings, true, "config");
            let errors = findings.iter().filter(|f| f.level == Level::Error).count();
            Ok(if errors == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        LynxCommand::Show {
            workspace,
            device,
            program_data,
        } => {
            let ws = Workspace::read(workspace)?;
            let (inst, problems) = Instrument::read_auto(&ws, program_data);
            for p in problems {
                println!("could not read {p}");
            }
            let in_ws = ws.devices.iter().find(|d| &d.name == device);
            println!(
                "{device} in workspace {}: {}",
                ws.name,
                in_ws
                    .map(|d| format!("device {} ({})", d.id, d.class_name))
                    .unwrap_or_else(|| "NOT in Workspace.config".into())
            );
            let path = ws
                .folder
                .join("Configuration")
                .join(format!("{device}.config"));
            let comps = mm4_format::instrument::read_device_config(&path)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            for c in &comps {
                let get = |k: &str| {
                    c.settings
                        .iter()
                        .find(|(s, _)| s == k)
                        .map(|(_, v)| v.as_str())
                        .unwrap_or("")
                };
                let mut extra = Vec::new();
                for k in [
                    "Type",
                    "Connection",
                    "GantryRobotArm",
                    "ZAxis",
                    "Description",
                ] {
                    if !get(k).is_empty() {
                        extra.push(format!("{k}={}", get(k)));
                    }
                }
                println!("  {:<15} {:<14} {}", c.kind, c.name, extra.join("  "));
            }
            for w in ws
                .worktables
                .iter()
                .filter(|w| w.name.starts_with(&format!("{device}.")))
            {
                println!("  worktable {}: {} locations", w.name, w.locations.len());
            }
            for (list, names) in &inst.lists {
                println!(
                    "  {list}: {}",
                    if names.is_empty() {
                        "(empty)".into()
                    } else {
                        names.join(", ")
                    }
                );
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

#[derive(clap::Args)]
pub struct AllArgs {
    /// Workspace whose methods to check.
    methods_from: PathBuf,
    /// Workspace to check them against (default: the same one).
    #[arg(long)]
    against: Option<PathBuf>,
    /// Workspaces whose methods supply command ids (default: both above).
    #[arg(long = "learn-from")]
    learn_from: Vec<PathBuf>,
    /// List every method, not just the ones with errors.
    #[arg(long)]
    all: bool,
    /// MM4's ProgramData folder(s) with shared lists such as
    /// DDX.TipboxType.config and DDX.TipType.config.
    #[arg(long = "program-data")]
    program_data: Vec<PathBuf>,
}

/// `gj compat-all`: check every method of one workspace against another,
/// reading everything once.
pub fn all(args: &AllArgs) -> CliResult<ExitCode> {
    let source = Workspace::read(&args.methods_from)?;
    let target = match &args.against {
        Some(a) => Workspace::read(a)?,
        None => Workspace::read(&args.methods_from)?,
    };
    let (inst, _) = Instrument::read_auto(&target, &args.program_data);
    let mut learned = Vec::new();
    for f in &args.learn_from {
        let mut folders = Vec::new();
        crate::find_workspaces(f, 0, &mut folders)?;
        learned.extend(folders.iter().filter_map(|f| Workspace::read(f).ok()));
    }
    let catalog = if learned.is_empty() {
        CommandCatalog::from_workspaces([&source, &target])
    } else {
        CommandCatalog::from_workspaces(&learned)
    };
    let mut kinds: std::collections::BTreeMap<(String, String), Vec<String>> = Default::default();
    let (mut fit, mut total) = (0, 0);
    for mf in source.methods.iter().filter(|m| !m.archived) {
        let Ok(m) = &mf.method else { continue };
        total += 1;
        let findings = compat::check(m, &target, &inst, &catalog);
        let mut errors: Vec<(String, String)> = findings
            .iter()
            .filter(|f| f.level == Level::Error)
            .map(|f| (f.what.to_owned(), f.name.clone()))
            .collect();
        errors.sort();
        errors.dedup();
        let name = mf.path.display().to_string();
        if errors.is_empty() {
            fit += 1;
            if args.all {
                println!("fits  {name}");
            }
        } else {
            let summary: Vec<String> = errors.iter().map(|(w, n)| format!("{w} {n}")).collect();
            println!("ERROR {name}: {}", summary.join(", "));
            for e in errors {
                kinds.entry(e).or_default().push(name.clone());
            }
        }
    }
    println!(
        "\n{fit} of {total} methods from {} fit {} ({} command ids known)",
        source.name,
        target.name,
        catalog.len()
    );
    let mut by_count: Vec<_> = kinds.into_iter().collect();
    by_count.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
    for ((what, name), methods) in by_count {
        println!("  {:3} methods: {what} {name}", methods.len());
    }
    Ok(ExitCode::SUCCESS)
}
