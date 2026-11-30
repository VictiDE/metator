//! Tiling or stacking: one value for the whole system.

/// The arrangement in use for every window that is not floating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// Windows sit in their slots of the tiled layout.
    #[default]
    Tiling,
    /// Every window uses its free geometry.
    Stacking,
}

impl Mode {
    pub fn toggled(self) -> Mode {
        match self {
            Mode::Tiling => Mode::Stacking,
            Mode::Stacking => Mode::Tiling,
        }
    }
}

impl From<victi_config::Mode> for Mode {
    fn from(mode: victi_config::Mode) -> Mode {
        match mode {
            victi_config::Mode::Tiling => Mode::Tiling,
            victi_config::Mode::Stacking => Mode::Stacking,
        }
    }
}
