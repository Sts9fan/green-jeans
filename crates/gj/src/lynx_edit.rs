//! `gj lynx add-tool`, `gj lynx add-labware` and `gj deploy`: the command
//! line for `mm4_format::edit`, which does the work (the app uses it too).

use mm4_format::edit;
use std::path::PathBuf;
use std::process::ExitCode;

type CliResult<T> = Result<T, Box<dyn std::error::Error>>;

#[derive(clap::Args)]
pub struct AddToolArgs {
    /// The workspace to start from (it is copied, not changed).
    workspace: PathBuf,
    /// The config file that has the tools, e.g. another instrument's Lynx.config.
    #[arg(long)]
    from: PathBuf,
    /// A tool to add; repeat for several. NAME or NAME=NEWNAME to add it
    /// under another name (e.g. 96SV=96SV-2).
    #[arg(long = "tool", required = true)]
    tools: Vec<String>,
    /// Folder for the new workspace copy (must not exist yet).
    #[arg(long)]
    out: PathBuf,
    /// Add the tools with <Enabled>false</Enabled>. MM4 treats a disabled
    /// tool as absent: methods using it won't open and it has no command
    /// menu (27 Nov 2026). Leave tools enabled to open and edit methods.
    #[arg(long)]
    disabled: bool,
    /// The device whose config gets the tools.
    #[arg(long, default_value = "Lynx")]
    device: String,
}

#[derive(clap::Args)]
pub struct AddLabwareArgs {
    /// The workspace to add to: a copy made by gj (it has gj-changes.txt) is
    /// changed in place; anything else needs --out.
    workspace: PathBuf,
    /// The list file with the definitions, e.g. ProgramData's DDX.TipboxType.config.
    #[arg(long)]
    from: PathBuf,
    /// A labware or tip type to bring, by name or id; repeat for several.
    #[arg(long = "name", required = true)]
    names: Vec<String>,
    /// Make a new copy of the workspace here instead of changing it.
    #[arg(long)]
    out: Option<PathBuf>,
}

#[derive(clap::Args)]
pub struct DeployArgs {
    /// gj workspace copies to deploy (folders holding gj-changes.txt).
    #[arg(required = true)]
    copies: Vec<PathBuf>,
    /// MM4's Workspaces folder, e.g. "/Volumes/[C] Windows 11.hidden/MethodManager4/Workspaces".
    #[arg(long)]
    to: PathBuf,
    /// Also move these old gj copies (by folder name) out of Workspaces into
    /// gj-replaced; repeat for several.
    #[arg(long = "retire")]
    retire: Vec<String>,
    /// Only say what would happen.
    #[arg(long)]
    dry_run: bool,
}

fn report(lines: Vec<String>) -> CliResult<ExitCode> {
    for l in lines {
        println!("{l}");
    }
    Ok(ExitCode::SUCCESS)
}

pub fn add_tool(a: &AddToolArgs) -> CliResult<ExitCode> {
    report(
        edit::add_tool(&edit::AddToolArgs {
            workspace: a.workspace.clone(),
            from: a.from.clone(),
            tools: a.tools.clone(),
            out: a.out.clone(),
            disabled: a.disabled,
            device: a.device.clone(),
        })
        .map_err(|e| e.to_string())?,
    )
}

pub fn add_labware(a: &AddLabwareArgs) -> CliResult<ExitCode> {
    report(
        edit::add_labware(&edit::AddLabwareArgs {
            workspace: a.workspace.clone(),
            from: a.from.clone(),
            names: a.names.clone(),
            out: a.out.clone(),
        })
        .map_err(|e| e.to_string())?,
    )
}

pub fn deploy(a: &DeployArgs) -> CliResult<ExitCode> {
    report(
        edit::deploy(&edit::DeployArgs {
            copies: a.copies.clone(),
            to: a.to.clone(),
            retire: a.retire.clone(),
            dry_run: a.dry_run,
        })
        .map_err(|e| e.to_string())?,
    )
}
