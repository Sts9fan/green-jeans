//! Workspaces: a folder with `Workspace.config`, settings, variables,
//! `Configuration/` and `Methods/`.
//!
//! These files are plain .NET XmlSerializer output (one element per field),
//! not the object tree that methods use.

use crate::error::{Error, Result};
use crate::method::Method;
use crate::text::read_text;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Most method files read from one workspace.
pub const MAX_METHODS: usize = 10_000;
/// Deepest `Methods/` sub-folder searched.
pub const MAX_METHOD_DEPTH: usize = 16;

/// A device listed in `Workspace.config`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Device {
    pub name: String,
    /// Matches `Step::device_id` (compare case-insensitively).
    pub id: String,
    pub class_id: String,
    pub class_name: String,
    pub device_type: String,
}

/// A worktable location from `<Arm>.<Side>.Worktable.config`, in millimetres.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Location {
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub length: f64,
    pub width: f64,
    pub z_clearance: Option<f64>,
    pub is_waste: bool,
    pub waste_height: Option<f64>,
    pub waste_name: Option<String>,
}

/// A worktable: its file name and locations.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Worktable {
    /// e.g. `Lynx.Left` for `Lynx.Left.Worktable.config`.
    pub name: String,
    pub locations: Vec<Location>,
}

/// A method file in the workspace.
#[derive(Debug, Clone, Serialize)]
pub struct MethodFile {
    /// Relative to `Methods/`.
    pub path: PathBuf,
    /// Inside an `MMArchives` folder (an older saved copy).
    pub archived: bool,
    #[serde(skip)]
    pub method: Result<Method, String>,
}

/// Everything read from one workspace folder.
#[derive(Debug, Clone, Serialize)]
pub struct Workspace {
    pub folder: PathBuf,
    pub name: String,
    pub devices: Vec<Device>,
    pub variables: Vec<(String, String)>,
    pub settings: Vec<(String, String)>,
    pub worktables: Vec<Worktable>,
    pub methods: Vec<MethodFile>,
}

impl Workspace {
    /// Read a workspace folder. A method that fails to read is recorded with
    /// its error instead of stopping the whole workspace.
    pub fn read(folder: &Path) -> Result<Workspace> {
        let config = folder.join("Workspace.config");
        let (name, devices) = read_xml(&config, parse_workspace_config)?;
        let variables = optional(&folder.join("WorkspaceVariables.config"), parse_variables)?;
        let settings = optional(&folder.join("WorkspaceSettings.config"), parse_flat)?;

        let mut worktables = Vec::new();
        for path in sorted_entries(&folder.join("Configuration"))? {
            let file = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if let Some(name) = file.strip_suffix(".Worktable.config") {
                let locations = read_xml(&path, parse_locations)?;
                worktables.push(Worktable {
                    name: name.to_owned(),
                    locations,
                });
            }
        }

        let methods_dir = folder.join("Methods");
        let mut methods = Vec::new();
        collect_methods(&methods_dir, &methods_dir, 0, &mut methods)?;

        Ok(Workspace {
            folder: folder.to_path_buf(),
            name,
            devices,
            variables,
            settings,
            worktables,
            methods,
        })
    }

    /// The device a step runs on.
    pub fn device(&self, id: &str) -> Option<&Device> {
        self.devices.iter().find(|d| d.id.eq_ignore_ascii_case(id))
    }
}

fn collect_methods(root: &Path, dir: &Path, depth: usize, out: &mut Vec<MethodFile>) -> Result<()> {
    if depth > MAX_METHOD_DEPTH {
        return Err(Error::format(
            dir.display().to_string(),
            format!("Methods folders nested more than {MAX_METHOD_DEPTH} deep"),
        ));
    }
    for path in sorted_entries(dir)? {
        if path.is_dir() {
            collect_methods(root, &path, depth + 1, out)?;
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("met"))
        {
            if out.len() >= MAX_METHODS {
                return Err(Error::format(
                    root.display().to_string(),
                    format!("more than {MAX_METHODS} methods"),
                ));
            }
            let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
            let archived = rel.components().any(|c| c.as_os_str() == "MMArchives");
            out.push(MethodFile {
                method: Method::read(&path).map_err(|e| e.to_string()),
                path: rel,
                archived,
            });
        }
    }
    Ok(())
}

/// Directory entries sorted by name; a missing folder is empty.
fn sorted_entries(dir: &Path) -> Result<Vec<PathBuf>> {
    let io = |source| Error::Io {
        path: dir.to_path_buf(),
        source,
    };
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io(e)),
    };
    let mut paths = entries
        .map(|e| e.map(|e| e.path()).map_err(io))
        .collect::<Result<Vec<_>>>()?;
    // "._name" files are macOS attribute files, not part of the workspace.
    paths.retain(|p| {
        !p.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("._"))
    });
    paths.sort();
    Ok(paths)
}

fn read_xml<T>(path: &Path, parse: fn(roxmltree::Node<'_, '_>) -> Result<T>) -> Result<T> {
    let text = read_text(path)?;
    let doc = roxmltree::Document::parse(&text).map_err(|e| Error::from(e).in_file(path))?;
    parse(doc.root_element()).map_err(|e| e.in_file(path))
}

fn optional<T: Default>(path: &Path, parse: fn(roxmltree::Node<'_, '_>) -> Result<T>) -> Result<T> {
    if path.exists() {
        read_xml(path, parse)
    } else {
        Ok(T::default())
    }
}

fn elements<'a, 'i>(el: roxmltree::Node<'a, 'i>) -> impl Iterator<Item = roxmltree::Node<'a, 'i>> {
    el.children().filter(roxmltree::Node::is_element)
}

fn child<'a, 'i>(el: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
    elements(el).find(|c| c.tag_name().name() == name)
}

fn text_of(el: roxmltree::Node<'_, '_>, name: &str) -> String {
    child(el, name)
        .and_then(|c| c.text())
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn number(el: roxmltree::Node<'_, '_>, name: &str) -> Result<Option<f64>> {
    let text = text_of(el, name);
    if text.is_empty() {
        return Ok(None);
    }
    text.parse()
        .map(Some)
        .map_err(|_| Error::format(name, format!("{text:?} is not a number")))
}

fn expect_root(el: roxmltree::Node<'_, '_>, name: &str) -> Result<()> {
    if el.tag_name().name() == name {
        Ok(())
    } else {
        Err(Error::format(
            "root",
            format!("expected <{name}>, found <{}>", el.tag_name().name()),
        ))
    }
}

fn parse_workspace_config(root: roxmltree::Node<'_, '_>) -> Result<(String, Vec<Device>)> {
    expect_root(root, "Workspace")?;
    let devices = child(root, "Devices")
        .map(|d| {
            elements(d)
                .filter(|e| e.tag_name().name() == "Device")
                .map(|e| Device {
                    name: text_of(e, "Name"),
                    id: text_of(e, "Id"),
                    class_id: text_of(e, "ClassId"),
                    class_name: text_of(e, "ClassName"),
                    device_type: text_of(e, "DeviceType"),
                })
                .collect()
        })
        .unwrap_or_default();
    Ok((text_of(root, "Name"), devices))
}

fn parse_variables(root: roxmltree::Node<'_, '_>) -> Result<Vec<(String, String)>> {
    expect_root(root, "Workspace")?;
    Ok(child(root, "Variables")
        .map(|v| {
            elements(v)
                .filter(|e| e.tag_name().name() == "Variable")
                .map(|e| (text_of(e, "Name"), text_of(e, "Value")))
                .collect()
        })
        .unwrap_or_default())
}

/// Settings files: one child element per setting.
fn parse_flat(root: roxmltree::Node<'_, '_>) -> Result<Vec<(String, String)>> {
    Ok(elements(root)
        .map(|e| {
            (
                e.tag_name().name().to_owned(),
                e.text().unwrap_or_default().trim().to_owned(),
            )
        })
        .collect())
}

fn parse_locations(root: roxmltree::Node<'_, '_>) -> Result<Vec<Location>> {
    expect_root(root, "ArrayOfMMLocation")?;
    elements(root)
        .filter(|e| e.tag_name().name() == "MMLocation")
        .map(|e| {
            let need = |field: &str| {
                number(e, field)?.ok_or_else(|| {
                    Error::format(
                        format!("location {}", text_of(e, "Name")),
                        format!("no {field}"),
                    )
                })
            };
            let waste_name = text_of(e, "WasteName");
            Ok(Location {
                name: text_of(e, "Name"),
                x: need("XPos")?,
                y: need("YPos")?,
                z: need("ZPos")?,
                length: need("Length")?,
                width: need("Width")?,
                z_clearance: number(e, "ZClearance")?,
                is_waste: text_of(e, "IsWaste").eq_ignore_ascii_case("true"),
                waste_height: number(e, "WasteHeight")?,
                waste_name: (!waste_name.is_empty()).then_some(waste_name),
            })
        })
        .collect()
}

/// Folders at or below `dir` (up to 6 levels) holding a Workspace.config.
pub fn find_workspaces(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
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
        // is_dir follows symbolic links: a linked workspace folder counts.
        .filter(|p| p.is_dir())
        .filter(|p| {
            !p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        })
        .collect();
    dirs.sort();
    for d in dirs {
        find_workspaces(&d, depth + 1, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse<T>(xml: &str, f: fn(roxmltree::Node<'_, '_>) -> Result<T>) -> Result<T> {
        let doc = roxmltree::Document::parse(xml)?;
        f(doc.root_element())
    }

    #[test]
    fn reads_devices() -> Result<()> {
        let (name, devices) = parse(
            "<Workspace><Name>demo</Name><Devices><Device><Name>Logic</Name><Id>05fb</Id>\
             <ClassId>9687</ClassId><ClassName>Core</ClassName><DeviceType>X.Core</DeviceType>\
             </Device></Devices></Workspace>",
            parse_workspace_config,
        )?;
        assert_eq!(name, "demo");
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].class_name, "Core");
        Ok(())
    }

    #[test]
    fn reads_variables_and_settings() -> Result<()> {
        let vars = parse(
            "<Workspace><Variables><Variable><Name>t</Name><Value>23.6</Value></Variable>\
             <Variable><Name>e</Name><Value /></Variable></Variables></Workspace>",
            parse_variables,
        )?;
        assert_eq!(
            vars,
            vec![("t".into(), "23.6".into()), ("e".into(), String::new())]
        );
        let settings = parse("<Workspace><A>false</A><B>3</B></Workspace>", parse_flat)?;
        assert_eq!(settings[1], ("B".into(), "3".into()));
        Ok(())
    }

    #[test]
    fn reads_locations() -> Result<()> {
        let locs = parse(
            "<ArrayOfMMLocation><MMLocation><Name>Loc_01</Name><XPos>-3.12</XPos><YPos>-9.47</YPos>\
             <ZPos>-237.2</ZPos><Length>127.76</Length><Width>85.5</Width><IsWaste>false</IsWaste>\
             <WasteHeight>0</WasteHeight></MMLocation></ArrayOfMMLocation>",
            parse_locations,
        )?;
        assert_eq!(locs[0].z, -237.2);
        assert_eq!(locs[0].z_clearance, None);
        assert!(parse(
            "<ArrayOfMMLocation><MMLocation><Name>L</Name><XPos>x</XPos></MMLocation></ArrayOfMMLocation>",
            parse_locations
        )
        .is_err());
        Ok(())
    }
}
