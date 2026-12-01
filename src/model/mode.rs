//! Scrolling, tiling or stacking: one value for the whole system.

/// How every window that is not floating is arranged.
///
/// Scrolling and tiling both put windows in slots of their workspace's
/// layout ([`Mode::tiled`]): scrolling columns on a strip in scrolling mode,
/// the workspace's tiling layout (master and stack, monocle, grid, spiral,
/// dwindle, a scripted one) in tiling mode. Stacking gives every window its
/// free geometry; the layouts keep the slots of the mode it came from
/// (`Model::arrangement`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// Every workspace's layout is scrolling columns.
    #[default]
    Scrolling,
    /// Every workspace has its own tiling layout.
    Tiling,
    /// Every window uses its free geometry.
    Stacking,
}

impl Mode {
    /// Every mode, in the order `toggle-mode` goes through them.
    pub const ALL: [Mode; 3] = [Mode::Scrolling, Mode::Tiling, Mode::Stacking];

    /// The mode `toggle-mode` goes to: scrolling, tiling, stacking,
    /// scrolling again.
    pub fn next(self) -> Mode {
        match self {
            Mode::Scrolling => Mode::Tiling,
            Mode::Tiling => Mode::Stacking,
            Mode::Stacking => Mode::Scrolling,
        }
    }

    /// Windows sit in the slots of their workspace's layout (scrolling or
    /// tiling), not at their free geometry.
    pub fn tiled(self) -> bool {
        self != Mode::Stacking
    }

    /// The name the socket, the tags and `metator.toml` use.
    pub fn name(self) -> &'static str {
        match self {
            Mode::Scrolling => "scrolling",
            Mode::Tiling => "tiling",
            Mode::Stacking => "stacking",
        }
    }

    pub fn from_name(name: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.name() == name)
    }
}

impl From<victi_config::Mode> for Mode {
    fn from(mode: victi_config::Mode) -> Mode {
        match mode {
            victi_config::Mode::Scrolling => Mode::Scrolling,
            victi_config::Mode::Tiling => Mode::Tiling,
            victi_config::Mode::Stacking => Mode::Stacking,
        }
    }
}

impl From<Mode> for victi_config::Mode {
    fn from(mode: Mode) -> victi_config::Mode {
        match mode {
            Mode::Scrolling => victi_config::Mode::Scrolling,
            Mode::Tiling => victi_config::Mode::Tiling,
            Mode::Stacking => victi_config::Mode::Stacking,
        }
    }
}
