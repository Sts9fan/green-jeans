//! A module's settings file, `Configuration/<name>.config`, written by the
//! plug-in's Find modules: model, serial number, port, address, demo flag.

use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct ModuleConfig {
    pub name: String,
    pub model: String,
    pub serial: String,
    pub port: String,
    pub address: String,
    /// A demo module: always simulated.
    pub demo: bool,
}

impl ModuleConfig {
    pub fn read(workspace: &Path, name: &str) -> Result<ModuleConfig, String> {
        let path = workspace
            .join("Configuration")
            .join(format!("{name}.config"));
        let text = mm4_format::text::read_text(&path).map_err(|e| e.to_string())?;
        ModuleConfig::parse(&text)
    }

    pub fn parse(text: &str) -> Result<ModuleConfig, String> {
        let doc = roxmltree::Document::parse(text).map_err(|e| format!("invalid XML: {e}"))?;
        let component = doc
            .descendants()
            .find(|n| n.has_tag_name("Component"))
            .ok_or("no <Component> in the module's config")?;
        let field = |tag: &str| {
            component
                .children()
                .find(|c| c.has_tag_name(tag))
                .and_then(|c| c.text())
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        Ok(ModuleConfig {
            name: field("Name"),
            model: field("Model"),
            serial: field("ModuleSerial"),
            port: field("Port"),
            address: field("Address"),
            demo: field("Demo").eq_ignore_ascii_case("true"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_module_config() -> Result<(), String> {
        let c = ModuleConfig::parse(
            "<DynamicDevices.Components><Component><Name>thetaTemp-1</Name>\
             <Model>thetaTemp</Model><ModuleSerial>91000001</ModuleSerial><Port></Port>\
             <Address>0</Address><Demo>true</Demo></Component></DynamicDevices.Components>",
        )?;
        assert_eq!(c.model, "thetaTemp");
        assert_eq!(c.serial, "91000001");
        assert!(c.demo);
        Ok(())
    }
}
