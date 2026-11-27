//! The theta ODM product range, from the plug-in's product names: thetaTemp
//! (TL-T), thetaShake (TL-S), thetaShake HT (TL-HS) and thetaFlex (TL-TS), the
//! shakers in 2K, 3K and 5K sizes.

/// What a module can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// Temperature only.
    Temp,
    /// Shaking only.
    Shake,
    /// Shaking with heating.
    ShakeHt,
    /// Shaking with heating and cooling.
    Flex,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Product {
    pub family: Family,
    /// The model as written in the module's config, e.g. `thetaShake HT 3K`.
    pub model: String,
    /// Top speed: 2000, 3000 or 5000 rpm from the size; `None` without a mixer.
    pub max_rpm: Option<u32>,
}

/// Lowest shaking speed (the plug-in's "200–… rpm").
pub const MIN_RPM: u32 = 200;
/// Longest shake or hold: 48 hours.
pub const MAX_SHAKE_SECONDS: f64 = 48.0 * 3600.0;

impl Product {
    /// Recognise a model name such as `thetaTemp` or `thetaFlex 5K`.
    pub fn from_model(model: &str) -> Option<Product> {
        let m = model.trim();
        // Longest prefix first: "thetaShake HT" before "thetaShake".
        let (family, rest) = [
            ("thetaShake HT", Family::ShakeHt),
            ("thetaShake", Family::Shake),
            ("thetaFlex", Family::Flex),
            ("thetaTemp", Family::Temp),
        ]
        .into_iter()
        .find_map(|(prefix, family)| m.strip_prefix(prefix).map(|rest| (family, rest)))?;
        let max_rpm = match (family, rest.trim()) {
            (Family::Temp, "") => None,
            (Family::Temp, _) => return None,
            (_, "2K") => Some(2000),
            (_, "3K") => Some(3000),
            (_, "5K") => Some(5000),
            _ => return None,
        };
        Some(Product {
            family,
            model: m.to_owned(),
            max_rpm,
        })
    }

    pub fn can_shake(&self) -> bool {
        self.family != Family::Temp
    }

    pub fn can_heat(&self) -> bool {
        self.family != Family::Shake
    }

    /// Shakers hold the plate with a clamp; thetaTemp has none.
    pub fn has_clamp(&self) -> bool {
        self.can_shake()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_models() {
        let p = |m| Product::from_model(m).map(|p| (p.family, p.max_rpm));
        assert_eq!(p("thetaTemp"), Some((Family::Temp, None)));
        assert_eq!(p("thetaShake 2K"), Some((Family::Shake, Some(2000))));
        assert_eq!(p("thetaShake HT 3K"), Some((Family::ShakeHt, Some(3000))));
        assert_eq!(p("thetaFlex 5K"), Some((Family::Flex, Some(5000))));
        assert_eq!(p("thetaShake"), None);
        assert_eq!(p("thetaTemp 2K"), None);
        assert_eq!(p("BioShake"), None);
    }
}
