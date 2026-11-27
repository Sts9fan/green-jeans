//! `gj lynx add-tool`: copy a workspace and add tools (heads) to the copy's
//! device config from another config file. The original workspace is never
//! changed. Elements are copied as text, so the copy keeps MM4's own layout.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

type CliResult<T> = Result<T, Box<dyn std::error::Error>>;

/// Largest workspace this copies (a workspace is a few MB).
const MAX_COPY_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(clap::Args)]
pub struct AddToolArgs {
    /// The workspace to start from (it is copied, not changed).
    workspace: PathBuf,
    /// The config file that has the tools, e.g. another instrument's Lynx.config.
    #[arg(long)]
    from: PathBuf,
    /// A tool to add; repeat for several. NAME or NAME=NEWNAME to add it
    /// under another name (e.g. 96SV=96ST).
    #[arg(long = "tool", required = true)]
    tools: Vec<String>,
    /// Folder for the new workspace copy (must not exist yet).
    #[arg(long)]
    out: PathBuf,
    /// Add the tools with <Enabled>false</Enabled>.
    #[arg(long)]
    disabled: bool,
    /// The device whose config gets the tools.
    #[arg(long, default_value = "Lynx")]
    device: String,
}

/// One top-level element of a config file, as text.
struct Element {
    kind: String,
    name: String,
    text: String,
    settings: Vec<(String, String)>,
}

fn elements(text: &str) -> CliResult<Vec<Element>> {
    let doc = roxmltree::Document::parse(text)?;
    Ok(doc
        .root_element()
        .children()
        .filter(roxmltree::Node::is_element)
        .filter_map(|el| {
            let field = |tag: &str| {
                el.children()
                    .find(|c| c.has_tag_name(tag))
                    .and_then(|c| c.text())
                    .map(|t| t.trim().to_owned())
            };
            let name = field("Name")?;
            let settings = el
                .children()
                .filter(roxmltree::Node::is_element)
                .map(|c| {
                    (
                        c.tag_name().name().to_owned(),
                        c.text().unwrap_or_default().trim().to_owned(),
                    )
                })
                .collect();
            Some(Element {
                kind: el.tag_name().name().to_owned(),
                name,
                text: text.get(el.range())?.to_owned(),
                settings,
            })
        })
        .collect())
}

fn setting<'a>(e: &'a Element, key: &str) -> Option<&'a str> {
    e.settings
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty())
}

/// Replace the text of the first `<tag>…</tag>` in an element.
fn set_field(text: &str, tag: &str, value: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let a = text.find(&open)? + open.len();
    let b = a + text[a..].find(&close)?;
    Some(format!("{}{value}{}", &text[..a], &text[b..]))
}

/// Remove `<!-- … -->` from copied text (an unclosed one is kept as is, and
/// then fails the config check below).
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<!--") {
        let Some(end) = rest[start..].find("-->") else {
            break;
        };
        out.push_str(&rest[..start]);
        rest = &rest[start + end + 3..];
    }
    out.push_str(rest);
    out
}

/// Write `text` with the same byte-order mark (or none) as `original` had.
fn write_like(original: &Path, out: &Path, text: &str) -> CliResult<()> {
    let had_bom = std::fs::read(original)?.starts_with(&[0xEF, 0xBB, 0xBF]);
    let mut bytes = Vec::with_capacity(text.len() + 3);
    if had_bom {
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    bytes.extend_from_slice(text.as_bytes());
    std::fs::write(out, bytes)?;
    Ok(())
}

fn copy_dir(from: &Path, to: &Path, budget: &mut u64) -> CliResult<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let path = entry.path();
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_dir(&path, &target, budget)?;
        } else if kind.is_file() {
            let size = entry.metadata()?.len();
            *budget = budget
                .checked_sub(size)
                .ok_or("the workspace is larger than gj will copy (2 GB)")?;
            std::fs::copy(&path, &target)?;
        }
        // Symbolic links are skipped: a workspace has none.
    }
    Ok(())
}

pub fn add_tool(args: &AddToolArgs) -> CliResult<ExitCode> {
    if args.out.exists() {
        return Err(format!("{} already exists; choose a new folder", args.out.display()).into());
    }
    let config_rel = Path::new("Configuration").join(format!("{}.config", args.device));
    let target_path = args.workspace.join(&config_rel);
    let target_text = mm4_format::text::read_text(&target_path)?;
    let source_text = mm4_format::text::read_text(&args.from)?;
    let target = elements(&target_text)?;
    let source = elements(&source_text)?;

    // What to add: the tools, then any axis they need that the target lacks.
    let mut adds: Vec<(String, String)> = Vec::new(); // (description, element text)
    let mut notes: Vec<String> = Vec::new();
    let mut needed_files: Vec<String> = Vec::new();
    let has = |name: &str, adds: &[(String, String)]| {
        target.iter().any(|e| e.name == name)
            || adds.iter().any(|(d, _)| d.ends_with(&format!(" {name}")))
    };
    for spec in &args.tools {
        let (name, new_name) = match spec.split_once('=') {
            Some((a, b)) => (a.trim(), b.trim()),
            None => (spec.trim(), spec.trim()),
        };
        let tool = source.iter().find(|e| e.name == name).ok_or_else(|| {
            let names: Vec<_> = source
                .iter()
                .map(|e| format!("{} {}", e.kind, e.name))
                .collect();
            format!(
                "{} has no {name}; it has: {}",
                args.from.display(),
                names.join(", ")
            )
        })?;
        if has(new_name, &adds) {
            return Err(format!("{} already has a {new_name}", target_path.display()).into());
        }
        for key in ["PlungerAxis", "ZAxis"] {
            if let Some(axis) = setting(tool, key) {
                if !has(axis, &adds) {
                    let Some(ax) = source.iter().find(|e| e.name == axis) else {
                        notes.push(format!(
                            "{name} needs axis {axis}, which neither config defines"
                        ));
                        continue;
                    };
                    let mut text = ax.text.clone();
                    if args.disabled {
                        text = set_field(&text, "Enabled", "false").unwrap_or(text);
                    }
                    if let Some(f) = setting(ax, "IniFile") {
                        needed_files.push(f.to_owned());
                    }
                    adds.push((format!("{} {}", ax.kind, ax.name), text));
                }
            }
        }
        if let Some(arm) = setting(tool, "GantryRobotArm") {
            if !target
                .iter()
                .any(|e| e.kind == "GantryRobotArm" && e.name == arm)
            {
                notes.push(format!(
                    "{name} is on arm {arm}, which {} doesn't have",
                    target_path.display()
                ));
            }
        }
        for key in ["LoadToolMethod", "UnloadToolMethod"] {
            if let Some(m) = setting(tool, key) {
                notes.push(format!(
                    "{name}'s {key} is the method \"{m}\"; it isn't copied (put it in the workspace's Methods folder to swap tools)"
                ));
            }
        }
        let mut text = tool.text.clone();
        if new_name != name {
            text = set_field(&text, "Name", new_name).ok_or("tool has no <Name>")?;
        }
        if args.disabled {
            text = set_field(&text, "Enabled", "false").unwrap_or(text);
        }
        let label = if new_name == name {
            format!("{} {name}", tool.kind)
        } else {
            format!("{} {name} as {new_name}", tool.kind)
        };
        adds.push((label, text));
    }

    // Insert before the root's closing tag (after the last component).
    let close = target_text
        .rfind("</")
        .ok_or("the config has no closing tag")?;
    let mut new_text = String::with_capacity(target_text.len() + 4096);
    new_text.push_str(target_text[..close].trim_end());
    // No XML comments: MM4 reads every child of the root as a component, and
    // two comments fail the whole workspace with "An item with the same key
    // has already been added. Param = " (27 Nov 2026). What was added is
    // recorded in gj-changes.txt instead.
    for (_, text) in &adds {
        new_text.push_str("\r\n  ");
        new_text.push_str(&strip_comments(text));
    }
    new_text.push_str("\r\n");
    new_text.push_str(&target_text[close..]);
    // The result must still read as a config file, with no comments.
    elements(&new_text)?;
    if new_text.contains("<!--") && !target_text.contains("<!--") {
        return Err(
            "a copied element still holds a comment; MM4 would refuse the workspace".into(),
        );
    }

    let mut budget = MAX_COPY_BYTES;
    copy_dir(&args.workspace, &args.out, &mut budget)?;
    write_like(&target_path, &args.out.join(&config_rel), &new_text)?;

    // Settings files the added axes name, from next to the source config.
    let source_dir = args
        .from
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    for f in needed_files {
        let src = source_dir.join(&f);
        let dst = args.out.join("Configuration").join(&f);
        if dst.exists() {
            continue;
        }
        if src.is_file() {
            std::fs::copy(&src, &dst)?;
            println!("copied {f}");
        } else {
            notes.push(format!("{f} (an added axis's settings file) wasn't next to {}; copy it into Configuration/", args.from.display()));
        }
    }

    // Give the copy its own workspace name, so MM4 shows which one is open.
    let ws_config = args.out.join("Workspace.config");
    if let (Ok(text), Some(folder)) = (
        mm4_format::text::read_text(&ws_config),
        args.out.file_name(),
    ) {
        if let Some(renamed) = set_field(&text, "Name", &folder.to_string_lossy()) {
            write_like(
                &args.workspace.join("Workspace.config"),
                &ws_config,
                &renamed,
            )?;
        }
    }

    println!(
        "Made {} (a copy of {}), with in {}:",
        args.out.display(),
        args.workspace.display(),
        config_rel.display()
    );
    for (label, _) in &adds {
        println!(
            "  + {label}{}",
            if args.disabled { " (disabled)" } else { "" }
        );
    }
    for n in &notes {
        println!("  note: {n}");
    }
    let mut record = format!(
        "Made by gj lynx add-tool from {}\r\nTools from {}{}:\r\n",
        args.workspace.display(),
        args.from.display(),
        if args.disabled { " (disabled)" } else { "" }
    );
    for (label, _) in &adds {
        record.push_str(&format!("  + {label}\r\n"));
    }
    for n in &notes {
        record.push_str(&format!("  note: {n}\r\n"));
    }
    std::fs::write(args.out.join("gj-changes.txt"), record)?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_and_disables_a_copied_element() -> CliResult<()> {
        let config = "<DynamicDevices.Components>\n  <PipetteTool>\n    <Name>96SV</Name>\n    \
                      <Enabled>true</Enabled>\n    <PlungerAxis>Head Motor</PlungerAxis>\n  </PipetteTool>\n\
                      </DynamicDevices.Components>";
        let els = elements(config)?;
        assert_eq!(els.len(), 1);
        assert_eq!(setting(&els[0], "PlungerAxis"), Some("Head Motor"));
        let text = set_field(&els[0].text, "Name", "96ST").unwrap_or_default();
        let text = set_field(&text, "Enabled", "false").unwrap_or_default();
        assert!(text.contains("<Name>96ST</Name>") && text.contains("<Enabled>false</Enabled>"));
        assert!(text.starts_with("<PipetteTool>") && text.ends_with("</PipetteTool>"));
        assert!(!text.contains("<!--"));
        assert_eq!(strip_comments("a<!-- x -->b<!--y-->c"), "abc");
        Ok(())
    }
}
