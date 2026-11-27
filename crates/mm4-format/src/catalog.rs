//! Command ids. In a `.met` file a step's `CommandId` (repeated as the `VID`
//! parameter) names the command *type*: every If step in every method has the
//! same id. MM4 cannot open a step whose id it doesn't know, so a method we
//! write must use the ids MM4 itself wrote. They are collected here from
//! existing methods.

use crate::method::Method;
use crate::workspace::Workspace;
use std::collections::BTreeMap;

/// Command name -> id, per device class (`Core`, `Liquid Handler Device`, …).
#[derive(Debug, Clone, Default)]
pub struct CommandCatalog {
    ids: BTreeMap<(String, String), String>,
    /// Ids seen with more than one id for the same name (kept for reports).
    pub conflicts: Vec<(String, String, String)>,
}

impl CommandCatalog {
    /// Learn the ids used by every readable method in these workspaces.
    pub fn from_workspaces<'a>(workspaces: impl IntoIterator<Item = &'a Workspace>) -> Self {
        let mut c = CommandCatalog::default();
        for ws in workspaces {
            for mf in &ws.methods {
                if let Ok(m) = &mf.method {
                    c.learn(ws, m);
                }
            }
        }
        c
    }

    fn learn(&mut self, ws: &Workspace, m: &Method) {
        for s in &m.steps {
            let Some(device) = ws.device(&s.device_id) else {
                continue;
            };
            let key = (device.class_name.clone(), s.command_name.clone());
            let id = s.command_id.to_lowercase();
            match self.ids.get(&key) {
                None => {
                    self.ids.insert(key, id);
                }
                Some(known) if *known != id => {
                    self.conflicts.push((key.0.clone(), key.1.clone(), id));
                }
                Some(_) => {}
            }
        }
    }

    /// The id MM4 uses for this command on this device class.
    pub fn id(&self, class_name: &str, command_name: &str) -> Option<&str> {
        self.ids
            .get(&(class_name.to_owned(), command_name.to_owned()))
            .map(String::as_str)
    }

    /// Whether this id is known for this device class (any command name).
    pub fn knows(&self, class_name: &str, id: &str) -> Option<&str> {
        self.ids
            .iter()
            .find(|((c, _), v)| c == class_name && v.eq_ignore_ascii_case(id))
            .map(|((_, name), _)| name.as_str())
    }

    /// Device classes that use this command id.
    pub fn classes_for_id(&self, id: &str) -> Vec<String> {
        let mut classes: Vec<String> = self
            .ids
            .iter()
            .filter(|(_, v)| v.eq_ignore_ascii_case(id))
            .map(|((c, _), _)| c.clone())
            .collect();
        classes.dedup();
        classes
    }

    /// Whether any method we have uses a device of this class.
    pub fn has_class(&self, class_name: &str) -> bool {
        self.ids.keys().any(|(c, _)| c == class_name)
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
}
