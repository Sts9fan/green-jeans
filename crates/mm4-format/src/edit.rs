//! Workspace edits, always made in copies: add tools (heads) from another
//! device config, bring in labware definitions, and deploy gj-made copies into
//! MM4's Workspaces folder. Each returns report lines for the caller to show.
//! The original workspace is never changed. Elements are copied as text, so a
//! copy keeps MM4's own layout.

use std::path::{Path, PathBuf};

/// Errors from workspace edits.
pub type EditResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Largest workspace this copies (a workspace is a few MB).
const MAX_COPY_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, Default)]
pub struct AddToolArgs {
    /// The workspace to start from (it is copied, not changed).
    pub workspace: PathBuf,
    /// The config file that has the tools, e.g. another instrument's Lynx.config.
    pub from: PathBuf,
    /// A tool to add; repeat for several. NAME or NAME=NEWNAME to add it
    /// under another name (e.g. 96SV=96SV-2).
    pub tools: Vec<String>,
    /// Folder for the new workspace copy (must not exist yet).
    pub out: PathBuf,
    /// Add the tools with <Enabled>false</Enabled>. MM4 treats a disabled
    /// tool as absent: methods using it won't open and it has no command
    /// menu (27 Nov 2026). Leave tools enabled to open and edit methods.
    pub disabled: bool,
    /// The device whose config gets the tools.
    pub device: String,
}

/// One top-level element of a config file, as text.
struct Element {
    kind: String,
    name: String,
    text: String,
    settings: Vec<(String, String)>,
}

fn elements(text: &str) -> EditResult<Vec<Element>> {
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
fn write_like(original: &Path, out: &Path, text: &str) -> EditResult<()> {
    let had_bom = std::fs::read(original)?.starts_with(&[0xEF, 0xBB, 0xBF]);
    let mut bytes = Vec::with_capacity(text.len() + 3);
    if had_bom {
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    bytes.extend_from_slice(text.as_bytes());
    std::fs::write(out, bytes)?;
    Ok(())
}

/// Copy file contents only (no macOS attributes), for writing onto MM4's PC.
fn copy_dir_plain(from: &Path, to: &Path, budget: &mut u64) -> EditResult<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_string_lossy().starts_with("._") {
            continue;
        }
        let path = entry.path();
        let target = to.join(&name);
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_dir_plain(&path, &target, budget)?;
        } else if kind.is_file() {
            let size = entry.metadata()?.len();
            *budget = budget
                .checked_sub(size)
                .ok_or("the workspace is larger than gj will copy (2 GB)")?;
            let mut src = std::fs::File::open(&path)?;
            let mut dst = std::fs::File::create(&target)?;
            std::io::copy(&mut src, &mut dst)?;
        }
    }
    Ok(())
}

/// Delete "._name" files (macOS attribute files) under `dir`; returns how many.
fn remove_apple_double(dir: &Path) -> EditResult<usize> {
    let mut n = 0;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            n += remove_apple_double(&path)?;
        } else if entry.file_name().to_string_lossy().starts_with("._") {
            std::fs::remove_file(&path)?;
            n += 1;
        }
    }
    Ok(n)
}

fn copy_dir(from: &Path, to: &Path, budget: &mut u64) -> EditResult<()> {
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

pub fn add_tool(args: &AddToolArgs) -> EditResult<Vec<String>> {
    let mut log: Vec<String> = Vec::new();
    // `out` == `workspace` adds to a copy gj made, in place (for bringing
    // tools from a second source into a copy just made).
    let in_place = args.out == args.workspace;
    if in_place && !made_by_gj(&args.workspace) {
        return Err("only a copy gj made can be changed in place; give a new folder".into());
    }
    if !in_place && args.out.exists() {
        return Err(format!("{} already exists; choose a new folder", args.out.display()).into());
    }
    let config_rel = Path::new("Configuration").join(format!("{}.config", args.device));
    let target_path = args.workspace.join(&config_rel);
    let target_text = crate::text::read_text(&target_path)?;
    let source_text = crate::text::read_text(&args.from)?;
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

    if !in_place {
        let mut budget = MAX_COPY_BYTES;
        copy_dir(&args.workspace, &args.out, &mut budget)?;
    }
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
            log.push(format!("copied {f}"));
        } else {
            notes.push(format!("{f} (an added axis's settings file) wasn't next to {}; copy it into Configuration/", args.from.display()));
        }
    }

    // Give the copy its own workspace name, so MM4 shows which one is open.
    let ws_config = args.out.join("Workspace.config");
    if in_place {
        // Already named.
    } else if let (Ok(text), Some(folder)) =
        (crate::text::read_text(&ws_config), args.out.file_name())
    {
        if let Some(renamed) = set_field(&text, "Name", &folder.to_string_lossy()) {
            write_like(
                &args.workspace.join("Workspace.config"),
                &ws_config,
                &renamed,
            )?;
        }
    }

    log.push(if in_place {
        format!(
            "Added to {}, in {}:",
            args.out.display(),
            config_rel.display()
        )
    } else {
        format!(
            "Made {} (a copy of {}), with in {}:",
            args.out.display(),
            args.workspace.display(),
            config_rel.display()
        )
    });
    for (label, _) in &adds {
        log.push(format!(
            "  + {label}{}",
            if args.disabled { " (disabled)" } else { "" }
        ));
    }
    for n in &notes {
        log.push(format!("  note: {n}"));
    }
    let mut record = if in_place {
        std::fs::read_to_string(args.out.join("gj-changes.txt")).unwrap_or_default()
    } else {
        format!(
            "Made by gj lynx add-tool from {}\r\n",
            args.workspace.display()
        )
    };
    record.push_str(&format!(
        "Tools from {}{}:\r\n",
        args.from.display(),
        if args.disabled { " (disabled)" } else { "" }
    ));
    for (label, _) in &adds {
        record.push_str(&format!("  + {label}\r\n"));
    }
    for n in &notes {
        record.push_str(&format!("  note: {n}\r\n"));
    }
    std::fs::write(args.out.join("gj-changes.txt"), record)?;
    Ok(log)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_and_disables_a_copied_element() -> EditResult<()> {
        let config = "<DynamicDevices.Components>\n  <PipetteTool>\n    <Name>96SV</Name>\n    \
                      <Enabled>true</Enabled>\n    <PlungerAxis>Head Motor</PlungerAxis>\n  </PipetteTool>\n\
                      </DynamicDevices.Components>";
        let els = elements(config)?;
        assert_eq!(els.len(), 1);
        assert_eq!(setting(&els[0], "PlungerAxis"), Some("Head Motor"));
        let text = set_field(&els[0].text, "Name", "96SV-2").unwrap_or_default();
        let text = set_field(&text, "Enabled", "false").unwrap_or_default();
        assert!(text.contains("<Name>96SV-2</Name>") && text.contains("<Enabled>false</Enabled>"));
        assert!(text.starts_with("<PipetteTool>") && text.ends_with("</PipetteTool>"));
        assert!(!text.contains("<!--"));
        assert_eq!(strip_comments("a<!-- x -->b<!--y-->c"), "abc");
        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub struct AddLabwareArgs {
    /// The workspace to add to: a copy made by gj (it has gj-changes.txt) is
    /// changed in place; anything else needs --out.
    pub workspace: PathBuf,
    /// The list file with the definitions, e.g. ProgramData's DDX.TipboxType.config.
    pub from: PathBuf,
    /// A labware or tip type to bring, by name or id; repeat for several.
    pub names: Vec<String>,
    /// Make a new copy of the workspace here instead of changing it.
    pub out: Option<PathBuf>,
}

/// The root of an empty list is written `<ArrayOfMMLabware … />`: open it.
fn open_root(text: &str) -> Option<String> {
    let doc = roxmltree::Document::parse(text).ok()?;
    let root = doc.root_element();
    if root.children().any(|c| c.is_element()) || !text[root.range()].ends_with("/>") {
        return Some(text.to_owned());
    }
    let range = root.range();
    let tag = &text[range.clone()];
    let opened = format!(
        "{}>\r\n</{}>",
        tag.trim_end_matches("/>").trim_end(),
        root.tag_name().name()
    );
    Some(format!(
        "{}{opened}{}",
        &text[..range.start],
        &text[range.end..]
    ))
}

/// Insert element texts before the root's closing tag.
fn insert_elements(text: &str, elements: &[String]) -> EditResult<String> {
    let text = open_root(text).ok_or("the list file isn't valid XML")?;
    let close = text.rfind("</").ok_or("the list file has no closing tag")?;
    let mut out = String::with_capacity(text.len() + 8192);
    out.push_str(text[..close].trim_end());
    for e in elements {
        out.push_str("\r\n  ");
        out.push_str(&strip_comments(e));
    }
    out.push_str("\r\n");
    out.push_str(&text[close..]);
    roxmltree::Document::parse(&out)?;
    Ok(out)
}

/// A list entry: name, id, its text, and (for a tip box) its tip type's id.
type ListItem = (String, String, String, Option<String>);

/// List entries (children of the root).
fn list_items(text: &str) -> EditResult<Vec<ListItem>> {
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
            Some((
                field("Name")?,
                field("Id").unwrap_or_default(),
                text.get(el.range())?.to_owned(),
                field("TipTypeId"),
            ))
        })
        .collect())
}

/// `Kind` of a list file name: `DDX.TipboxType.config` -> `TipboxType`.
fn kind_of(path: &Path) -> Option<String> {
    let file = path.file_name()?.to_str()?;
    let stem = file.strip_suffix(".config")?;
    Some(stem.rsplit_once('.')?.1.to_owned())
}

pub fn add_labware(args: &AddLabwareArgs) -> EditResult<Vec<String>> {
    let mut log: Vec<String> = Vec::new();
    let ws = match &args.out {
        Some(out) => {
            if out.exists() {
                return Err(
                    format!("{} already exists; choose a new folder", out.display()).into(),
                );
            }
            let mut budget = MAX_COPY_BYTES;
            copy_dir(&args.workspace, out, &mut budget)?;
            out.clone()
        }
        None => {
            if !args.workspace.join("gj-changes.txt").is_file() {
                return Err(format!(
                    "{} wasn't made by gj; pass --out to make a copy instead of changing it",
                    args.workspace.display()
                )
                .into());
            }
            args.workspace.clone()
        }
    };
    let kind = kind_of(&args.from)
        .ok_or("can't tell what list --from is (expected e.g. DDX.TipboxType.config)")?;
    let source = crate::text::read_text(&args.from)?;
    let items = list_items(&source)?;

    // (kind, element texts) to add; a tip box brings its tip type.
    let mut adds: Vec<(String, Vec<String>, Vec<String>)> = Vec::new(); // kind, texts, labels
    let mut push =
        |kind: &str, text: String, label: String| match adds.iter_mut().find(|(k, _, _)| k == kind)
        {
            Some((_, texts, labels)) => {
                texts.push(text);
                labels.push(label);
            }
            None => adds.push((kind.to_owned(), vec![text], vec![label])),
        };
    let tip_types = args.from.parent().and_then(|dir| {
        let prefix = args
            .from
            .file_name()?
            .to_str()?
            .split('.')
            .next()?
            .to_owned();
        let path = dir.join(format!("{prefix}.TipType.config"));
        crate::text::read_text(&path).ok().map(|t| (path, t))
    });
    for want in &args.names {
        let (name, id, text, tip_id) = items
            .iter()
            .find(|(n, i, _, _)| n == want || i.eq_ignore_ascii_case(want))
            .cloned()
            .ok_or_else(|| {
                let names: Vec<_> = items.iter().map(|i| i.0.clone()).collect();
                format!(
                    "{} has no {want}; it has: {}",
                    args.from.display(),
                    names.join(", ")
                )
            })?;
        push(&kind, text, format!("{kind} {name} ({id})"));
        if let (Some(tip_id), Some((path, tips))) = (tip_id, &tip_types) {
            if let Some((tname, tid, ttext, _)) = list_items(tips)?
                .into_iter()
                .find(|(_, i, _, _)| i.eq_ignore_ascii_case(&tip_id))
            {
                push(
                    "TipType",
                    ttext,
                    format!(
                        "TipType {tname} ({tid}), for {name}, from {}",
                        path.display()
                    ),
                );
            }
        }
    }

    let mut record = String::new();
    for (kind, texts, labels) in &adds {
        let target = ws.join(format!("User.{kind}.config"));
        let existing = crate::text::read_text(&target).unwrap_or_else(|_| {
            format!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<ArrayOfMM{}{} />",
                if kind == "TipType" {
                    "TipType"
                } else {
                    "Labware"
                },
                ""
            )
        });
        let have = list_items(&existing)?;
        let (mut new_texts, mut new_labels) = (Vec::new(), Vec::new());
        for (t, l) in texts.iter().zip(labels) {
            let id = list_items(&format!("<r>{t}</r>"))?
                .first()
                .map(|i| i.1.clone())
                .unwrap_or_default();
            if have.iter().any(|h| h.1.eq_ignore_ascii_case(&id)) {
                log.push(format!("  already there: {l}"));
                continue;
            }
            new_texts.push(t.clone());
            new_labels.push(l.clone());
        }
        if new_texts.is_empty() {
            continue;
        }
        let updated = insert_elements(&existing, &new_texts)?;
        if target.is_file() {
            write_like(&target, &target, &updated)?;
        } else {
            std::fs::write(&target, updated)?;
        }
        for l in &new_labels {
            log.push(format!("  + {l} -> User.{kind}.config"));
            record.push_str(&format!("  + {l} -> User.{kind}.config\r\n"));
        }
    }
    let record_path = ws.join("gj-changes.txt");
    let mut prior = std::fs::read_to_string(&record_path).unwrap_or_default();
    prior.push_str(&format!(
        "Labware from {}:\r\n{record}",
        args.from.display()
    ));
    std::fs::write(&record_path, prior)?;
    log.push(format!("Workspace {}", ws.display()));
    Ok(log)
}

#[cfg(test)]
mod labware_tests {
    use super::*;

    #[test]
    fn adds_to_an_empty_list() -> EditResult<()> {
        let empty = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<ArrayOfMMLabware xmlns:version=\"0.00\" />";
        let item = "<MMLabware><Id>c9792d9f</Id><Name>DDX-96-1250F</Name></MMLabware>".to_owned();
        let out = insert_elements(empty, std::slice::from_ref(&item))?;
        let items = list_items(&out)?;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].0, "DDX-96-1250F");
        assert!(out.contains("xmlns:version=\"0.00\""));
        // And to a list that already has entries.
        let two = insert_elements(
            &out,
            &["<MMLabware><Id>x</Id><Name>B</Name></MMLabware>".to_owned()],
        )?;
        assert_eq!(list_items(&two)?.len(), 2);
        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub struct DeployArgs {
    /// gj workspace copies to deploy (folders holding gj-changes.txt).
    pub copies: Vec<PathBuf>,
    /// MM4's Workspaces folder, e.g. "/Volumes/[C] Windows 11.hidden/MethodManager4/Workspaces".
    pub to: PathBuf,
    /// Also move these old gj copies (by folder name) out of Workspaces into
    /// gj-replaced; repeat for several.
    pub retire: Vec<String>,
    /// Only say what would happen.
    pub dry_run: bool,
}

fn made_by_gj(dir: &Path) -> bool {
    dir.join("gj-changes.txt").is_file()
}

/// `gj deploy`: put gj's workspace copies into MM4's Workspaces folder.
/// Only folders gj made are ever written; a gj copy already there is moved
/// aside to `<MM4>/gj-replaced/`, never deleted.
pub fn deploy(args: &DeployArgs) -> EditResult<Vec<String>> {
    let mut log: Vec<String> = Vec::new();
    if !args.to.is_dir() {
        return Err(format!(
            "{} isn't a folder (is the VM running and its drive shared?)",
            args.to.display()
        )
        .into());
    }
    let replaced = args.to.parent().unwrap_or(&args.to).join("gj-replaced");
    let stamp = {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        // Seconds since 1970: unique and sorts by time.
        format!("t{secs}")
    };
    for old in &args.retire {
        let target = args.to.join(old);
        if !target.is_dir() {
            log.push(format!(
                "nothing to retire: {} isn't there",
                target.display()
            ));
            continue;
        }
        if !made_by_gj(&target) {
            return Err(format!(
                "{} wasn't made by gj; gj never moves your own workspaces",
                target.display()
            )
            .into());
        }
        let aside = replaced.join(format!("{old}_{stamp}"));
        if args.dry_run {
            log.push(format!(
                "would move {} to {}",
                target.display(),
                aside.display()
            ));
        } else {
            std::fs::create_dir_all(&replaced)?;
            std::fs::rename(&target, &aside)?;
            log.push(format!("moved {old} to {}", aside.display()));
        }
    }
    for copy in &args.copies {
        let name = copy.file_name().ok_or("a copy has no folder name")?;
        if !made_by_gj(copy) {
            return Err(format!(
                "{} wasn't made by gj (no gj-changes.txt); not deploying it",
                copy.display()
            )
            .into());
        }
        let target = args.to.join(name);
        if target.exists() && !made_by_gj(&target) {
            return Err(format!(
                "{} exists and wasn't made by gj; gj never replaces your own workspaces",
                target.display()
            )
            .into());
        }
        let staging = args
            .to
            .join(format!(".gj-staging-{}", name.to_string_lossy()));
        if args.dry_run {
            if target.exists() {
                log.push(format!(
                    "would move {} to {}",
                    target.display(),
                    replaced
                        .join(format!("{}_{stamp}", name.to_string_lossy()))
                        .display()
                ));
            }
            log.push(format!(
                "would copy {} to {}",
                copy.display(),
                target.display()
            ));
            continue;
        }
        if staging.exists() {
            return Err(format!(
                "{} is left from an interrupted deploy; remove it first",
                staging.display()
            )
            .into());
        }
        let mut budget = MAX_COPY_BYTES;
        copy_dir_plain(copy, &staging, &mut budget)?;
        // A Mac writing to a Windows share adds "._name" files for its file
        // attributes; MM4 would see them as broken methods and configs.
        let removed = remove_apple_double(&staging)?;
        if removed > 0 {
            log.push(format!("removed {removed} macOS ._ files from the copy"));
        }
        if target.exists() {
            std::fs::create_dir_all(&replaced)?;
            let aside = replaced.join(format!("{}_{stamp}", name.to_string_lossy()));
            std::fs::rename(&target, &aside)?;
            log.push(format!(
                "moved the old {} to {}",
                name.to_string_lossy(),
                aside.display()
            ));
        }
        std::fs::rename(&staging, &target)?;
        log.push(format!("deployed {}", target.display()));
    }
    Ok(log)
}

#[cfg(test)]
mod deploy_tests {
    use super::*;

    #[test]
    fn removes_mac_attribute_files_only() -> EditResult<()> {
        let dir = std::env::temp_dir().join(format!("gj-deploy-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Methods"))?;
        std::fs::write(dir.join("Methods/a.met"), "x")?;
        std::fs::write(dir.join("Methods/._a.met"), "x")?;
        std::fs::write(dir.join("._Methods"), "x")?;
        assert_eq!(remove_apple_double(&dir)?, 2);
        assert!(dir.join("Methods/a.met").is_file());
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }
}

/// Turn a disabled tool on (MM4 treats a disabled tool as absent). Changes a
/// gj-made copy in place; anything else is copied to `out` first.
pub fn enable_tool(
    workspace: &Path,
    device: &str,
    tool: &str,
    out: Option<&Path>,
) -> EditResult<Vec<String>> {
    let mut log = Vec::new();
    let ws = match out {
        Some(out) => {
            if out.exists() {
                return Err(
                    format!("{} already exists; choose a new folder", out.display()).into(),
                );
            }
            let mut budget = MAX_COPY_BYTES;
            copy_dir(workspace, out, &mut budget)?;
            out.to_path_buf()
        }
        None if workspace.join("gj-changes.txt").is_file() => workspace.to_path_buf(),
        None => return Err("not a gj-made copy; give a folder for a new copy".into()),
    };
    let path = ws.join("Configuration").join(format!("{device}.config"));
    let text = crate::text::read_text(&path)?;
    let el = elements(&text)?
        .into_iter()
        .find(|e| e.name == tool)
        .ok_or_else(|| format!("{device}.config has no {tool}"))?;
    let enabled = set_field(&el.text, "Enabled", "true")
        .ok_or_else(|| format!("{tool} has no <Enabled> setting"))?;
    let new_text = text.replacen(&el.text, &enabled, 1);
    elements(&new_text)?;
    write_like(&path, &path, &new_text)?;
    log.push(format!("Enabled {} {tool} in {}", el.kind, path.display()));
    let record = ws.join("gj-changes.txt");
    let mut prior = std::fs::read_to_string(&record)
        .unwrap_or_else(|_| format!("Made by gj from {}\r\n", workspace.display()));
    prior.push_str(&format!("  enabled {} {tool}\r\n", el.kind));
    std::fs::write(&record, prior)?;
    Ok(log)
}

/// The tools in one device config file: (kind, name).
pub fn tools_in_file(path: &Path) -> Vec<(String, String)> {
    let Ok(text) = crate::text::read_text(path) else {
        return Vec::new();
    };
    let Ok(els) = elements(&text) else {
        return Vec::new();
    };
    els.into_iter()
        .filter(|e| {
            matches!(
                e.kind.as_str(),
                "PipetteTool" | "Gripper" | "BarcodeReader" | "LightTower" | "Tool"
            )
        })
        .map(|e| (e.kind, e.name))
        .collect()
}

/// Tools (by kind and name) in every device config file under these
/// folders (current and `.bak`), for offering as sources: (file, kind, name).
pub fn find_tools(folders: &[PathBuf], device: &str) -> Vec<(PathBuf, String, String)> {
    let mut out = Vec::new();
    let mut seen_files = Vec::new();
    let mut visit = |path: PathBuf| {
        if seen_files.contains(&path) {
            return;
        }
        seen_files.push(path.clone());
        for (kind, name) in tools_in_file(&path) {
            out.push((path.clone(), kind, name));
        }
    };
    for f in folders {
        let mut workspaces = Vec::new();
        collect_workspaces(f, 0, &mut workspaces);
        for ws in workspaces {
            let dir = ws.join("Configuration");
            for name in [format!("{device}.config"), format!("{device}.config.bak")] {
                let p = dir.join(&name);
                if p.is_file() {
                    visit(p);
                }
            }
        }
        // Loose config files, e.g. one copied from another instrument.
        if let Ok(entries) = std::fs::read_dir(f) {
            for e in entries.flatten() {
                let p = e.path();
                if p.file_name()
                    .is_some_and(|n| n.to_string_lossy() == format!("{device}.config"))
                {
                    visit(p);
                }
            }
        }
    }
    out
}

fn collect_workspaces(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if dir.join("Workspace.config").is_file() {
        out.push(dir.to_path_buf());
        return;
    }
    if depth >= 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for d in dirs {
        collect_workspaces(&d, depth + 1, out);
    }
}

/// The folder to change: a new copy at `out`, or `workspace` itself when
/// it's a copy gj made.
fn copy_target(workspace: &Path, out: Option<&Path>) -> EditResult<PathBuf> {
    match out {
        Some(out) => {
            if out.exists() {
                return Err(
                    format!("{} already exists; choose a new folder", out.display()).into(),
                );
            }
            let mut budget = MAX_COPY_BYTES;
            copy_dir(workspace, out, &mut budget)?;
            Ok(out.to_path_buf())
        }
        None if made_by_gj(workspace) => Ok(workspace.to_path_buf()),
        None => Err("not a gj-made copy; give a folder for a new copy".into()),
    }
}

fn xml_escape(v: &str) -> String {
    v.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn record(ws: &Path, from: &Path, line: &str) -> EditResult<()> {
    let path = ws.join("gj-changes.txt");
    let mut prior = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| format!("Made by gj from {}\r\n", from.display()));
    prior.push_str(line);
    prior.push_str("\r\n");
    std::fs::write(&path, prior)?;
    Ok(())
}

/// Change settings of one component (`<Tag>value</Tag>` inside it) in a
/// device config, in a workspace copy. Each tag must appear once in the
/// component, so nothing nested is changed by mistake.
pub fn change_component(
    workspace: &Path,
    device: &str,
    component: &str,
    changes: &[(String, String)],
    out: Option<&Path>,
) -> EditResult<Vec<String>> {
    let rel = Path::new("Configuration").join(format!("{device}.config"));
    let text = crate::text::read_text(&workspace.join(&rel))?;
    let el = elements(&text)?
        .into_iter()
        .find(|e| e.name == component)
        .ok_or_else(|| format!("{device}.config has no {component}"))?;
    let mut new_el = el.text.clone();
    let mut log = Vec::new();
    for (tag, value) in changes {
        let n = new_el.matches(&format!("<{tag}>")).count();
        if n != 1 {
            return Err(format!(
                "{component}'s {tag} appears {n} times; change it in the file by hand"
            )
            .into());
        }
        new_el = set_field(&new_el, tag, &xml_escape(value)).ok_or("no such setting")?;
        log.push(format!("  {component}: {tag} = {value}"));
    }
    let new_text = text.replacen(&el.text, &new_el, 1);
    elements(&new_text)?;
    let ws = copy_target(workspace, out)?;
    let path = ws.join(&rel);
    write_like(&path, &path, &new_text)?;
    for l in &log {
        record(&ws, workspace, &format!("changed {}", l.trim()))?;
    }
    log.insert(0, format!("Changed {} in {}:", component, path.display()));
    Ok(log)
}

/// Remove one component from a device config, in a workspace copy.
pub fn remove_component(
    workspace: &Path,
    device: &str,
    component: &str,
    out: Option<&Path>,
) -> EditResult<Vec<String>> {
    let rel = Path::new("Configuration").join(format!("{device}.config"));
    let text = crate::text::read_text(&workspace.join(&rel))?;
    let el = elements(&text)?
        .into_iter()
        .find(|e| e.name == component)
        .ok_or_else(|| format!("{device}.config has no {component}"))?;
    // Take the element's own line(s) out, with the line break before it.
    let start = text.find(&el.text).ok_or("element not found")?;
    let mut line_start = text[..start].rfind('\n').unwrap_or(start);
    if text[..line_start].ends_with('\r') {
        line_start -= 1;
    }
    let end = start + el.text.len();
    let new_text = format!("{}{}", &text[..line_start], &text[end..]);
    elements(&new_text)?;
    let ws = copy_target(workspace, out)?;
    let path = ws.join(&rel);
    write_like(&path, &path, &new_text)?;
    record(
        &ws,
        workspace,
        &format!("  removed {} {component}", el.kind),
    )?;
    Ok(vec![format!(
        "Removed {} {component} from {}",
        el.kind,
        path.display()
    )])
}

#[cfg(test)]
mod component_tests {
    use super::*;

    #[test]
    fn changes_and_removes_components_in_a_copy() -> EditResult<()> {
        let src =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../test-workspaces/LO491 gj 96SV");
        if !src.is_dir() {
            return Ok(());
        }
        let out = std::env::temp_dir().join(format!("gj-comp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out);
        change_component(
            &src,
            "Lynx",
            "96SV",
            &[("Enabled".into(), "false".into())],
            Some(&out),
        )?;
        let cfg = crate::text::read_text(&out.join("Configuration/Lynx.config"))?;
        let el = elements(&cfg)?
            .into_iter()
            .find(|e| e.name == "96SV")
            .ok_or("gone")?;
        assert_eq!(setting(&el, "Enabled"), Some("false"));
        let before = elements(&cfg)?.len();
        remove_component(&out, "Lynx", "96SV", None)?;
        let cfg = crate::text::read_text(&out.join("Configuration/Lynx.config"))?;
        assert_eq!(elements(&cfg)?.len(), before - 1);
        assert!(std::fs::read_to_string(out.join("gj-changes.txt"))?.contains("removed"));
        let raw = std::fs::read(out.join("Configuration/Lynx.config"))?;
        assert!(!raw.windows(2).any(|w| w == b"\r\r"), "stray CR");
        std::fs::remove_dir_all(&out)?;
        Ok(())
    }
}
