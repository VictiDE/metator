//! Turning `metator.toml` (through victi-config) into what the parts of
//! metator take.

use std::path::PathBuf;

use victi_config::{ColumnsConfig, MetatorConfig};

use crate::layout::LayoutParams;
use crate::model::Mode;

/// The layout parameters of a configuration.
pub fn layout_params(columns: &ColumnsConfig) -> LayoutParams {
    LayoutParams {
        default_width: columns.default_width,
        gap: columns.gap,
        outer_gap: columns.outer_gap,
    }
}

/// The mode to start in.
pub fn start_mode(config: &MetatorConfig) -> Mode {
    config.mode.into()
}

/// The configuration directory to use when none is given:
/// `$XDG_CONFIG_HOME/victi` or `~/.config/victi`.
pub fn default_dir() -> Option<PathBuf> {
    victi_config::config_dir()
}
