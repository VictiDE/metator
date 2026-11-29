//! The sizes and places of free windows kept per app id between runs
//! (`model::Remembered`), in a small JSON file when one is named
//! (`METATOR_STATE_FILE`, or the seam's `state_file`):
//!
//! ```json
//! {"version": 1, "windows": {"foot": {"output": "DP-1", "x": 40, "y": 30, "w": 800, "h": 600}}}
//! ```
//!
//! `x` and `y` are from the usable area's top-left corner. A file that
//! cannot be read is left alone and nothing is remembered from it; writing
//! goes through a temporary file renamed over the old one.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::geom::{Point, Size};
use crate::model::Remembered;

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    windows: BTreeMap<String, Entry>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    output: String,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

/// What a file says, or nothing (logged) when it cannot be read.
pub fn load(path: &Path) -> BTreeMap<String, Remembered> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return BTreeMap::new(),
        Err(e) => {
            tracing::warn!("state file {}: {e}", path.display());
            return BTreeMap::new();
        }
    };
    match serde_json::from_str::<File>(&text) {
        Ok(file) => file
            .windows
            .into_iter()
            .filter(|(_, e)| e.w > 0 && e.h > 0)
            .map(|(app, e)| {
                (
                    app,
                    Remembered {
                        size: Size::new(e.w, e.h),
                        at: Point::new(e.x, e.y),
                        output: e.output,
                    },
                )
            })
            .collect(),
        Err(e) => {
            tracing::warn!("state file {}: not read ({e})", path.display());
            BTreeMap::new()
        }
    }
}

/// Writes the file.
pub fn save(path: &Path, remembered: &BTreeMap<String, Remembered>) -> std::io::Result<()> {
    let file = File {
        version: 1,
        windows: remembered
            .iter()
            .map(|(app, r)| {
                (
                    app.clone(),
                    Entry {
                        output: r.output.clone(),
                        x: r.at.x,
                        y: r.at.y,
                        w: r.size.w,
                        h: r.size.h,
                    },
                )
            })
            .collect(),
    };
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(&file).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}
