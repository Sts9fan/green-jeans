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
    /// The list it came from, e.g. `User.Labware.config`.
    pub list: String,
}

/// The names a workspace defines.
#[derive(Debug, Clone, Default)]
pub struct Instrument {
    /// Device name -> its components (only devices with a config file).
    pub components: BTreeMap<String, Vec<Component>>,
    /// List file name (e.g. `User.MotionProfile.config`) -> the names in it.
    pub lists: BTreeMap<String, Vec<String>>,
    pub labware: Vec<Labware>,
}

/// The `User.*.config` files that hold labware rather than names.
const LABWARE_LISTS: [&str; 3] = [
    "User.Labware.config",
    "User.TipboxType.config",
    "User.WasteType.config",
];

impl Instrument {
    /// Read what the workspace defines. Files that are missing or unreadable
    /// are skipped; `problems` says which.
    pub fn read(ws: &Workspace) -> (Instrument, Vec<String>) {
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
        let entries = std::fs::read_dir(&ws.folder)
            .map(|r| r.flatten().map(|e| e.path()).collect::<Vec<_>>());
        let mut files = entries.unwrap_or_default();
        files.sort();
        for path in files {
            let Some(file) = path.file_name().and_then(|f| f.to_str()).map(str::to_owned) else {
                continue;
            };
            if !(file.starts_with("User.") && file.ends_with(".config")) || file.contains(" - Copy")
            {
                continue;
            }
            let parsed = read_text(&path).map_err(|e| e.to_string()).and_then(|t| {
                roxmltree::Document::parse(&t)
                    .map_err(|e| e.to_string())
                    .map(|doc| list_entries(doc.root_element()))
            });
            match parsed {
                Ok(entries) => {
                    if LABWARE_LISTS.contains(&file.as_str()) {
                        inst.labware
                            .extend(entries.iter().map(|(id, name)| Labware {
                                id: id.clone(),
                                name: name.clone(),
                                list: file.clone(),
                            }));
                    }
                    inst.lists
                        .insert(file, entries.into_iter().map(|(_, n)| n).collect());
                }
                Err(e) => problems.push(format!("{}: {e}", path.display())),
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

    /// A `User.*.config` list, if the workspace has it.
    pub fn list(&self, file: &str) -> Option<&[String]> {
        self.lists.get(file).map(Vec::as_slice)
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

/// Each list entry's `Id` (may be empty) and `Name`.
fn list_entries(root: roxmltree::Node<'_, '_>) -> Vec<(String, String)> {
    root.children()
        .filter(roxmltree::Node::is_element)
        .filter_map(|el| {
            let field = |tag: &str| {
                el.children()
                    .find(|c| c.has_tag_name(tag))
                    .and_then(|c| c.text())
                    .map(|t| t.trim().to_owned())
            };
            Some((field("Id").unwrap_or_default(), field("Name")?))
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
