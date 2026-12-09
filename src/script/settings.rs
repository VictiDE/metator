//! The scripts' settings: Rust values with built-in defaults until
//! victi-config has a schema for them (`[scripts]` of `metator.toml`).
//! The TOML they are meant to have, in `metator.toml`:
//!
//! ```toml
//! [scripts]
//! enabled = true          # load ~/.config/victi/metator/*.luau at all
//! dir = "~/.config/victi/metator"   # where the scripts are
//! watch = true            # load them again when a file there changes
//! eval = false            # `metator msg script eval CODE`
//! budget_ms = 100         # the longest one call may run, then it is cut
//! steps = 2000000         # the most interrupt checks (loop turns, calls) one call may take
//! load_budget_ms = 1000   # the same for running a file when it is loaded
//! memory_mb = 64          # each script's heap
//! max_failures = 3        # failed calls in a row before a script is disabled
//! ```

use std::path::PathBuf;
use std::time::Duration;

/// How scripts are run.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// `[scripts] enabled`: load scripts at all.
    pub enabled: bool,
    /// `[scripts] dir`: the folder whose `*.luau` files are the scripts
    /// (`init.luau` first). None: no scripts from files.
    pub dir: Option<PathBuf>,
    /// `[scripts] watch`: load the scripts again when a file there changes.
    pub watch: bool,
    /// `[scripts] eval`: `metator msg script eval CODE` runs code. Off by
    /// default: the socket has no authentication of its own.
    pub eval: bool,
    /// `[scripts] budget_ms`: the longest one call (a layout function, a
    /// hook, an action) may run before it is cut off.
    pub budget: Duration,
    /// `[scripts] steps`: how many interrupt checks (loop turns and calls,
    /// counted by Luau's VM) one call may take: the same script cut at the
    /// same place on any machine. The time budget cuts what is slow
    /// without turning (a library call on a large string).
    pub steps: u64,
    /// `[scripts] load_budget_ms`: the same for a file's own top level when
    /// it is loaded (the steps budget is ten times the call's).
    pub load_budget: Duration,
    /// `[scripts] memory_mb`: the heap of each script's VM.
    pub memory: usize,
    /// `[scripts] max_failures`: failed calls (errors, cuts, results that
    /// cannot be used) in a row after which a script is disabled until it
    /// changes or is enabled again.
    pub max_failures: u32,
    /// The scripts of the enabled plugins that may run (victi.toml
    /// `[plugins]`, victi-config's `plugin::metator_scripts`), loaded after
    /// the folder's as `plugin:ID`.
    pub plugins: Vec<victi_config::plugin::MetatorScript>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: true,
            dir: None,
            watch: true,
            eval: false,
            budget: Duration::from_millis(100),
            steps: 2_000_000,
            load_budget: Duration::from_millis(1000),
            memory: 64 << 20,
            max_failures: 3,
            plugins: Vec::new(),
        }
    }
}

impl Settings {
    /// The default settings with the scripts in `<config dir>/metator`.
    pub fn in_config_dir(config: &std::path::Path) -> Settings {
        Settings {
            dir: Some(config.join("metator")),
            ..Settings::default()
        }
    }
}
