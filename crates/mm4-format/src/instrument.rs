//! A workspace's instrument configuration: what methods refer to by name.
//!
//! - `Configuration/<device>.config` (e.g. `Lynx.config`): arms, axes and
//!   tools (pipettors, grippers, barcode readers, light towers), each a child
//!   element with a `<Name>`.
//! - `User.*.config` lists: motion profiles, axis and gripper speeds, VVP
//!   pressures, pipette schemes, tip types, and labware (with ids).

use crate::text::read_text;
use crate::workspace::Workspace;
use std::collections::BTreeMap;
use std::path::Path;

/// One named component in a device's config file.
#[derive(Debug, Clone, PartialEq)]
pub struct Component {
    /// The element: `Axis`, `PipetteTool`, `Gripper`, `BarcodeReader`, …
    pub kind: String,
    pub name: String,
    /// Every setting in file order (a tag can repeat, as `MinVelocity` does
    /// in our Gripper).
    pub settings: Vec<(String, String)>,
}

/// A labware definition from a `User.*.config` labware list.
#[derive(Debug, Clone, PartialEq)]
pub struct Labware {
    pub id: String,
    pub name: String,
    /// The definition's own `<Category>`: Plate, Tipbox, Waste, …
    pub category: Option<String>,
    /// The list it came from, e.g. `User.Labware.config`.
    pub list: String,
}

/// The names a workspace defines.
#[derive(Debug, Clone, Default)]
pub struct Instrument {
    /// Device name -> its components (only devices with a config file).
    pub components: BTreeMap<String, Vec<Component>>,
    /// List kind (e.g. `MotionProfile`, `TipType`) -> the names in it, from
    /// the workspace and any ProgramData folders read.
    pub lists: BTreeMap<String, Vec<String>>,
    pub labware: Vec<Labware>,
}

/// List kinds that hold labware (with ids) rather than plain names.
pub const LABWARE_KINDS: [&str; 3] = ["Labware", "TipboxType", "WasteType"];

/// The list files MM4 reads, by kind: `User.MotionProfile.config` and
/// `DDX.TipType.config` are kinds `MotionProfile` and `TipType`.
const LIST_KINDS: [&str; 10] = [
    "Labware",
    "TipboxType",
    "WasteType",
    "TipType",
    "MotionProfile",
    "AxisSpeed",
    "GripperSpeed",
    "VVPPressure",
    "PipetteScheme",
    "Plate",
];

/// `<prefix>.<Kind>.config` -> `Kind`, for the kinds above; copies such as
/// `User.PipetteScheme - Copy.config` are not lists MM4 reads.
fn list_kind(file: &str) -> Option<String> {
    let stem = file.strip_suffix(".config")?;
    let (_, kind) = stem.rsplit_once('.')?;
    LIST_KINDS.contains(&kind).then(|| kind.to_owned())
}

impl Instrument {
    /// Read what the workspace defines. Files that are missing or unreadable
    /// are skipped; `problems` says which.
    pub fn read(ws: &Workspace) -> (Instrument, Vec<String>) {
        Instrument::read_with(ws, &[])
    }

    /// `read_with`, finding ProgramData from the workspace
    /// (`find_program_data`) when none is given.
    pub fn read_auto(
        ws: &Workspace,
        program_data: &[std::path::PathBuf],
    ) -> (Instrument, Vec<String>) {
        if program_data.is_empty() {
            Instrument::read_with(ws, &find_program_data(&ws.folder))
        } else {
            Instrument::read_with(ws, program_data)
        }
    }

    /// Read what the workspace defines, plus the shared lists in
    /// `program_data` folders (MM4's ProgramData holds e.g.
    /// `DDX.TipboxType.config` and `DDX.TipType.config`). Lists of the same
    /// kind are merged, as MM4 merges them.
    pub fn read_with(
        ws: &Workspace,
        program_data: &[std::path::PathBuf],
    ) -> (Instrument, Vec<String>) {
        let mut inst = Instrument::default();
        let mut problems = Vec::new();
        for d in &ws.devices {
            let path = ws
                .folder
                .join("Configuration")
                .join(format!("{}.config", d.name));
            if !path.is_file() {
                continue;
            }
            match read_components(&path) {
                Ok(c) => {
                    inst.components.insert(d.name.clone(), c);
                }
                Err(e) => problems.push(format!("{}: {e}", path.display())),
            }
        }
        // Workspace lists are `User.<Kind>.config`; ProgramData has any prefix.
        let mut dirs: Vec<(&Path, bool)> = vec![(ws.folder.as_path(), true)];
        dirs.extend(program_data.iter().map(|d| (d.as_path(), false)));
        for (dir, user_only) in dirs {
            let mut files = std::fs::read_dir(dir)
                .map(|r| r.flatten().map(|e| e.path()).collect::<Vec<_>>())
                .unwrap_or_default();
            files.sort();
            for path in files {
                let Some(file) = path.file_name().and_then(|f| f.to_str()).map(str::to_owned)
                else {
                    continue;
                };
                let Some(kind) = list_kind(&file) else {
                    continue;
                };
                if file.starts_with("._") {
                    continue;
                }
                if user_only && !file.starts_with("User.") {
                    continue;
                }
                let parsed = read_text(&path).map_err(|e| e.to_string()).and_then(|t| {
                    roxmltree::Document::parse(&t)
                        .map_err(|e| e.to_string())
                        .map(|doc| list_entries(doc.root_element()))
                });
                match parsed {
                    Ok(entries) => {
                        if LABWARE_KINDS.contains(&kind.as_str()) {
                            for (id, name, category) in &entries {
                                // The same definition can be in two files (ProgramData
                                // keeps a copy of User.Labware.config): keep the first.
                                if !inst.labware.iter().any(|l| l.id.eq_ignore_ascii_case(id)) {
                                    inst.labware.push(Labware {
                                        id: id.clone(),
                                        name: name.clone(),
                                        category: category.clone(),
                                        list: path.display().to_string(),
                                    });
                                }
                            }
                        }
                        let names = inst.lists.entry(kind).or_default();
                        for (_, n, _) in entries {
                            if !names.contains(&n) {
                                names.push(n);
                            }
                        }
                    }
                    Err(e) => problems.push(format!("{}: {e}", path.display())),
                }
            }
        }
        (inst, problems)
    }

    /// Components of one kind on a device, e.g. the `Axis` names of `Lynx`.
    pub fn names(&self, device: &str, kinds: &[&str]) -> Vec<&str> {
        self.components
            .get(device)
            .map(|c| {
                c.iter()
                    .filter(|c| kinds.contains(&c.kind.as_str()))
                    .map(|c| c.name.as_str())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A list by kind (`MotionProfile`, `TipType`, …), if any file had it.
    pub fn list(&self, kind: &str) -> Option<&[String]> {
        self.lists.get(kind).map(Vec::as_slice)
    }
}

fn read_components(path: &Path) -> Result<Vec<Component>, String> {
    let text = read_text(path).map_err(|e| e.to_string())?;
    let doc = roxmltree::Document::parse(&text).map_err(|e| e.to_string())?;
    Ok(doc
        .root_element()
        .children()
        .filter(roxmltree::Node::is_element)
        .filter_map(|el| {
            let name = el
                .children()
                .find(|c| c.has_tag_name("Name"))
                .and_then(|c| c.text())?
                .trim()
                .to_owned();
            let settings = el
                .children()
                .filter(roxmltree::Node::is_element)
                .filter(|c| !c.has_tag_name("Name"))
                .map(|c| {
                    (
                        c.tag_name().name().to_owned(),
                        c.text().unwrap_or_default().trim().to_owned(),
                    )
                })
                .collect();
            Some(Component {
                kind: el.tag_name().name().to_owned(),
                name,
                settings,
            })
        })
        .collect())
}

/// Each list entry's `Id` (may be empty), `Name` and `Category` (if any).
fn list_entries(root: roxmltree::Node<'_, '_>) -> Vec<(String, String, Option<String>)> {
    root.children()
        .filter(roxmltree::Node::is_element)
        .filter_map(|el| {
            let field = |tag: &str| {
                el.children()
                    .find(|c| c.has_tag_name(tag))
                    .and_then(|c| c.text())
                    .map(|t| t.trim().to_owned())
            };
            Some((
                field("Id").unwrap_or_default(),
                field("Name")?,
                field("Category"),
            ))
        })
        .collect()
}

/// One difference between two device configs.
#[derive(Debug, Clone, PartialEq)]
pub enum ConfigDiff {
    /// A component only the first config has.
    OnlyFirst(Component),
    /// A component only the second config has.
    OnlySecond(Component),
    /// The same component with a different setting (`None` = not set).
    Setting {
        kind: String,
        name: String,
        setting: String,
        first: Option<String>,
        second: Option<String>,
    },
}

/// Compare two device configs component by component.
pub fn diff_components(first: &[Component], second: &[Component]) -> Vec<ConfigDiff> {
    let key = |c: &Component| (c.kind.clone(), c.name.clone());
    let mut out = Vec::new();
    for a in first {
        match second.iter().find(|b| key(b) == key(a)) {
            None => out.push(ConfigDiff::OnlyFirst(a.clone())),
            Some(b) => {
                // Compare the n-th occurrence of each tag with the n-th in the other.
                let occurrences = |c: &Component| {
                    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
                    c.settings
                        .iter()
                        .map(|(k, v)| {
                            let n = seen.entry(k.clone()).or_default();
                            *n += 1;
                            ((k.clone(), *n), v.clone())
                        })
                        .collect::<BTreeMap<_, _>>()
                };
                let (sa, sb) = (occurrences(a), occurrences(b));
                let mut tags: Vec<_> = sa.keys().chain(sb.keys()).cloned().collect();
                tags.sort();
                tags.dedup();
                for t in tags {
                    let (x, y) = (sa.get(&t).cloned(), sb.get(&t).cloned());
                    if x != y {
                        let setting = if t.1 > 1 {
                            format!("{} (#{})", t.0, t.1)
                        } else {
                            t.0.clone()
                        };
                        out.push(ConfigDiff::Setting {
                            kind: a.kind.clone(),
                            name: a.name.clone(),
                            setting,
                            first: x,
                            second: y,
                        });
                    }
                }
            }
        }
    }
    for b in second {
        if !first.iter().any(|a| key(a) == key(b)) {
            out.push(ConfigDiff::OnlySecond(b.clone()));
        }
    }
    out
}

/// Read one device config file (e.g. `Configuration/Lynx.config`).
pub fn read_device_config(path: &Path) -> Result<Vec<Component>, String> {
    read_components(path)
}

/// Is this a folder of MM4 lists (tip boxes, tip types, labware)?
fn holds_lists(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|r| {
        r.flatten().any(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.ends_with(".config")
                && [".TipboxType.", ".TipType.", ".Labware."]
                    .iter()
                    .any(|k| n.contains(k))
                && !n.starts_with("._")
        })
    })
}

/// MM4's ProgramData for a workspace, found without asking:
///
/// - on an installed MM4 (the workspace under `<drive>/MethodManager4/Workspaces`),
///   `<drive>/ProgramData/MethodManager4` and its neighbours that hold lists;
/// - otherwise a folder near the workspace named for its instrument (the
///   first word of the workspace's folder name, e.g. `LO491` for
///   "LO491 gj 96SV") that holds `*.TipboxType.config` and the like,
///   e.g. one copied from the instrument's PC.
///
/// The nearest match wins. Returns nothing when there is none.
pub fn find_program_data(workspace: &Path) -> Vec<std::path::PathBuf> {
    // Walking up needs the whole path, not a relative one.
    let full = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf());
    let workspace = full.as_path();
    let mut found = Vec::new();
    // Installed MM4: the drive root is the folder that has ProgramData.
    for a in workspace.ancestors().skip(1) {
        let pd = a.join("ProgramData");
        if pd.is_dir() && a.join("MethodManager4").is_dir() {
            for name in [
                "MethodManager4",
                "MethodManager4 Program Data",
                "Dynamic Devices",
            ] {
                let d = pd.join(name);
                if d.is_dir() && holds_lists(&d) {
                    found.push(d);
                }
            }
            // An installed MM4's lists are the right ones even if empty:
            // don't go looking at other instruments' folders.
            return found;
        }
    }
    let Some(folder) = workspace
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
    else {
        return found;
    };
    let instrument = folder
        .split_whitespace()
        .next()
        .unwrap_or(&folder)
        .to_owned();
    let mut budget = 3000usize; // directories to look at, at most
    for a in workspace.ancestors().skip(1).take(4) {
        let mut hits = Vec::new();
        scan_for_lists(a, &instrument, 0, &mut budget, &mut hits);
        if !hits.is_empty() {
            hits.sort_by_key(|p| p.components().count());
            found.push(hits.swap_remove(0));
            return found;
        }
    }
    found
}

fn scan_for_lists(
    dir: &Path,
    instrument: &str,
    depth: usize,
    budget: &mut usize,
    hits: &mut Vec<std::path::PathBuf>,
) {
    if depth > 3 || *budget == 0 {
        return;
    }
    *budget -= 1;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut dirs: Vec<std::path::PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    dirs.sort();
    for d in dirs {
        let name = d
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        // Skip hidden folders, build output and workspaces themselves.
        if name.starts_with('.')
            || d.join("CACHEDIR.TAG").exists()
            || d.join("Workspace.config").exists()
        {
            continue;
        }
        if name.eq_ignore_ascii_case(instrument) && holds_lists(&d) {
            hits.push(d);
            continue;
        }
        scan_for_lists(&d, instrument, depth + 1, budget, hits);
    }
}

#[cfg(test)]
mod find_program_data_tests {
    use super::*;

    #[test]
    fn finds_the_instruments_lists_near_a_workspace() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let ws = root.join("test-workspaces/LO491 gj 96SV");
        if !ws.is_dir() {
            return;
        }
        let pd = find_program_data(&ws);
        assert_eq!(pd.len(), 1, "{pd:?}");
        assert!(pd[0].ends_with("LO491"), "{pd:?}");
        assert!(pd[0].join("DDX.TipboxType.config").is_file());
        let ws = root.join("test-workspaces/LO111 gj gripper");
        let pd = find_program_data(&ws);
        assert!(pd.first().is_some_and(|p| p.ends_with("LO111")), "{pd:?}");
    }
}
