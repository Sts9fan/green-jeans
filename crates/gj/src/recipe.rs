//! `gj export` and `gj build`: methods as plain-text recipes and back
//! (`mm4_format::recipe` has the format).

use mm4_format::recipe;
use mm4_format::templates::Templates;
use mm4_format::{Method, Workspace};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

type CliResult<T> = Result<T, Box<dyn std::error::Error>>;

#[derive(clap::Args)]
pub struct ExportArgs {
    /// The method (.met) to write as a recipe.
    method: PathBuf,
    /// The workspace it belongs to (device names, usual values). Default: the
    /// workspace the method is in.
    #[arg(long)]
    workspace: Option<PathBuf>,
    /// Where to write the recipe. Default: next to the method, as NAME.recipe.
    /// `-` prints it.
    #[arg(long)]
    out: Option<PathBuf>,
    /// Write every parameter, not only those that differ from the usual
    /// values (the recipe then stands on its own).
    #[arg(long)]
    full: bool,
}

#[derive(clap::Args)]
pub struct BuildArgs {
    /// The recipe to build.
    recipe: PathBuf,
    /// The workspace to build it for.
    #[arg(long)]
    workspace: PathBuf,
    /// The method file to write. Default: next to the recipe, as NAME.met.
    #[arg(long)]
    out: Option<PathBuf>,
    /// Only check the recipe; write nothing.
    #[arg(long)]
    check: bool,
}

/// The workspace folder holding a method file (the folder above `Methods`).
fn workspace_of(method: &Path) -> Option<PathBuf> {
    method
        .ancestors()
        .find(|a| a.join("Workspace.config").is_file())
        .map(Path::to_path_buf)
}

pub fn export(a: &ExportArgs) -> CliResult<ExitCode> {
    let ws_dir = a
        .workspace
        .clone()
        .or_else(|| workspace_of(&a.method))
        .ok_or("the method isn't in a workspace; give --workspace")?;
    let ws = Workspace::read(&ws_dir)?;
    let (templates, n) = Templates::learn_near(&ws_dir);
    let m = Method::read(&a.method)?;
    let stem = a
        .method
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "method".into());
    let out = a
        .out
        .clone()
        .unwrap_or_else(|| a.method.with_file_name(format!("{stem}.recipe")));
    let to_stdout = out.as_os_str() == "-";
    let base = recipe::needs_base(&m);
    let base_name = format!("{stem}.base.met");
    let text = recipe::export(
        &m,
        &ws,
        &templates,
        a.full,
        base.as_ref().map(|_| base_name.as_str()),
    )?;
    // Check it builds back to the same method before writing anything.
    let parsed = recipe::parse(&text)?;
    let (back, _) = recipe::assemble(&parsed, &ws, &templates, base.clone())?;
    if !same(&back, &m) {
        return Err("the recipe doesn't build back to the same method; not written".into());
    }
    if to_stdout {
        print!("{text}");
        return Ok(ExitCode::SUCCESS);
    }
    std::fs::write(&out, &text)?;
    println!(
        "Wrote {} ({} steps; usual values from {n} workspace(s))",
        out.display(),
        m.steps.len()
    );
    if let Some(b) = base {
        let path = out.with_file_name(&base_name);
        b.save(&path)?;
        println!("Wrote {} (the layout and settings)", path.display());
    }
    Ok(ExitCode::SUCCESS)
}

pub fn build(a: &BuildArgs) -> CliResult<ExitCode> {
    let text = std::fs::read_to_string(&a.recipe)?;
    let r = recipe::parse(&text).map_err(|e| format!("{}: {e}", a.recipe.display()))?;
    let ws = Workspace::read(&a.workspace)?;
    let (templates, _) = Templates::learn_near(&a.workspace);
    let base = match &r.base {
        Some(b) => {
            let p = a.recipe.with_file_name(b);
            Some(Method::read(&p).map_err(|e| format!("base {}: {e}", p.display()))?)
        }
        None => None,
    };
    let (m, notes) = recipe::assemble(&r, &ws, &templates, base)
        .map_err(|e| format!("{}: {e}", a.recipe.display()))?;
    for n in &notes {
        println!("note: {n}");
    }
    if a.check {
        println!("{} builds: {} steps.", a.recipe.display(), m.steps.len());
        return Ok(ExitCode::SUCCESS);
    }
    let stem = a
        .recipe
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "method".into());
    let out = a
        .out
        .clone()
        .unwrap_or_else(|| a.recipe.with_file_name(format!("{stem}.met")));
    m.save(&out)?;
    println!("Wrote {} ({} steps)", out.display(), m.steps.len());
    Ok(ExitCode::SUCCESS)
}

/// The same method, but parameters may be in another order (MM4 keeps them
/// in a dictionary) and device ids may differ in case (a recipe uses the
/// workspace's spelling; MM4 reads either).
pub fn same(a: &Method, b: &Method) -> bool {
    let norm = |m: &Method| {
        let mut m = m.clone();
        for s in &mut m.steps {
            s.parameters.sort_by(|x, y| x.key.cmp(&y.key));
            s.device_id.make_ascii_lowercase();
        }
        m
    };
    norm(a) == norm(b)
}

#[derive(clap::Args)]
pub struct UseToolArgs {
    /// The method to convert.
    method: PathBuf,
    /// The workspace to convert it for. Default: the one it's in.
    #[arg(long)]
    workspace: Option<PathBuf>,
    /// The device whose head changes.
    #[arg(long, default_value = "Lynx")]
    device: String,
    /// The head the method uses now, e.g. 96ST.
    #[arg(long)]
    from: String,
    /// The head to use instead, e.g. 96SV.
    #[arg(long)]
    to: String,
    /// More workspaces to learn commands from (ones that use the new head).
    #[arg(long = "learn-from")]
    learn_from: Vec<PathBuf>,
    /// Where to write the converted method. Default: NAME <to>.met beside it.
    /// Giving the method's own path replaces it (the old one is kept as .met.bak).
    #[arg(long)]
    out: Option<PathBuf>,
    /// Remove steps that can't be moved to the new head (each is listed),
    /// so the method opens; otherwise they stay and MM4 won't open it.
    #[arg(long)]
    remove_unconverted: bool,
}

/// `gj use-tool`: move a method's steps from one head to another.
pub fn use_tool(a: &UseToolArgs) -> CliResult<ExitCode> {
    let ws_dir = a
        .workspace
        .clone()
        .or_else(|| workspace_of(&a.method))
        .ok_or("the method isn't in a workspace; give --workspace")?;
    let ws = Workspace::read(&ws_dir)?;
    let mut dirs = Vec::new();
    if let Some(parent) = ws_dir.parent() {
        mm4_format::workspace::find_workspaces(parent, 0, &mut dirs);
    }
    for d in &a.learn_from {
        mm4_format::workspace::find_workspaces(d, 0, &mut dirs);
    }
    dirs.push(ws_dir.clone());
    let wss: Vec<Workspace> = dirs
        .iter()
        .filter_map(|d| Workspace::read(d).ok())
        .collect();
    let templates = Templates::learn(&wss);
    let m = Method::read(&a.method)?;
    let (mut new, notes) =
        mm4_format::templates::use_tool(&m, &ws, &templates, &a.device, &a.from, &a.to);
    if notes
        .first()
        .is_some_and(|n| n.starts_with("0 step(s) moved"))
    {
        return Err(format!(
            "no steps could be moved to {}: none of the methods learned from has {} steps \
             (add a workspace that uses {} with --learn-from); nothing written",
            a.to, a.to, a.to
        )
        .into());
    }
    if a.remove_unconverted {
        let before = new.steps.len();
        let mut i = 0;
        new.steps.retain(|s| {
            let keep = s.device_label() != Some(a.from.as_str());
            if !keep {
                println!("removed step {i} {} (no {} version)", s.command_name, a.to);
            }
            i += 1;
            keep
        });
        if new.steps.len() != before {
            println!("(later step numbers move up)");
        }
    }
    for n in &notes {
        println!("{n}");
    }
    let stem = a
        .method
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "method".into());
    let out = a
        .out
        .clone()
        .unwrap_or_else(|| a.method.with_file_name(format!("{stem} {}.met", a.to)));
    new.save(&out)?;
    println!("Wrote {}", out.display());
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first_difference(a: &Method, b: &Method) -> String {
        if a.steps.len() != b.steps.len() {
            return format!("{} steps vs {}", a.steps.len(), b.steps.len());
        }
        for (i, (x, y)) in a.steps.iter().zip(&b.steps).enumerate() {
            if x.command_id != y.command_id {
                return format!("step {i} id");
            }
            if x.estimate_time != y.estimate_time {
                return format!(
                    "step {i} estimate {:?} vs {:?}",
                    x.estimate_time, y.estimate_time
                );
            }
            if x.other != y.other {
                return format!("step {i} other");
            }
            for p in &y.parameters {
                let q = x.parameters.iter().find(|q| q.key == p.key);
                if q.map(|q| &q.value) != Some(&p.value) {
                    return format!(
                        "step {i} {}: {:?} vs {:?}",
                        p.key,
                        q.map(|q| &q.value),
                        p.value
                    );
                }
            }
            if x.parameters.len() != y.parameters.len() {
                return format!(
                    "step {i} param count {} vs {}",
                    x.parameters.len(),
                    y.parameters.len()
                );
            }
            if x.device_id != y.device_id {
                return format!("step {i} device {} vs {}", x.device_id, y.device_id);
            }
            if x != y {
                return format!("step {i} other field");
            }
        }
        "method settings".into()
    }

    /// Every method we have → recipe → method gives the same method, both
    /// compact and full.
    #[test]
    fn every_method_round_trips() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let mut dirs = Vec::new();
        for d in [
            "test-workspaces",
            "target/MethodManager4/Workspaces",
            "target/LO111 MagTool",
        ] {
            mm4_format::workspace::find_workspaces(&root.join(d), 0, &mut dirs);
        }
        if dirs.is_empty() {
            return;
        }
        let (mut ok, mut bad) = (0, Vec::new());
        for dir in &dirs {
            let Ok(ws) = Workspace::read(dir) else {
                continue;
            };
            let (templates, _) = Templates::learn_near(dir);
            for mf in &ws.methods {
                let Ok(m) = &mf.method else { continue };
                for full in [false, true] {
                    let base = recipe::needs_base(m);
                    let r = recipe::export(m, &ws, &templates, full, Some("b.met"))
                        .and_then(|t| recipe::parse(&t).map(|r| (t, r)))
                        .and_then(|(_, r)| recipe::assemble(&r, &ws, &templates, base));
                    match r {
                        Ok((back, _)) if same(&back, m) => ok += 1,
                        Ok((back, _)) => bad.push(format!(
                            "{} (full {full}): {}",
                            mf.path.display(),
                            first_difference(&back, m)
                        )),
                        Err(e) => bad.push(format!("{} (full {full}): {e}", mf.path.display())),
                    }
                }
            }
        }
        assert!(
            bad.is_empty(),
            "{ok} ok, {} bad:\n{}",
            bad.len(),
            bad[..bad.len().min(15)].join("\n")
        );
        assert!(ok > 100, "only {ok}");
    }
}
