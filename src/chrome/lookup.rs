//! Where the scenes are: the folder of victi-shell's scenes whose `wm/`
//! metator draws with.
//!
//! The same places the rest of the session looks (victi-shell's supervisor
//! and victi-lock, the session launcher), in this order:
//!
//! 1. `--scenes DIR`;
//! 2. `METATOR_SCENES`;
//! 3. `VICTI_SCENES` (what the session launcher gives every part);
//! 4. `PREFIX/share/victi/scenes` for a metator installed as
//!    `PREFIX/bin/metator` (where `just install` puts them);
//! 5. `$XDG_DATA_HOME/victi/scenes` (`~/.local/share/victi/scenes`);
//! 6. `victi/scenes` in each folder of `$XDG_DATA_DIRS`
//!    (`/usr/local/share:/usr/share` when unset).
//!
//! A folder counts when it has `wm/frame/frame.scn`. One named explicitly
//! (1 and 2) is taken even without it, and the log says what is missing;
//! the others are skipped.

use std::path::{Path, PathBuf};

/// The scene a folder must have to count.
pub const MARKER: &str = "wm/frame/frame.scn";

/// What the lookup is given: the option and the environment, as plain
/// values so it can be tested.
#[derive(Debug, Clone, Default)]
pub struct Sources {
    pub flag: Option<PathBuf>,
    pub metator_scenes: Option<PathBuf>,
    pub victi_scenes: Option<PathBuf>,
    /// The running binary.
    pub exe: Option<PathBuf>,
    pub data_home: Option<PathBuf>,
    pub home: Option<PathBuf>,
    /// `$XDG_DATA_DIRS` as it is (colon-separated), if set.
    pub data_dirs: Option<String>,
}

impl Sources {
    /// From this process's environment.
    pub fn from_env(flag: Option<PathBuf>) -> Sources {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        Sources {
            flag,
            metator_scenes: var("METATOR_SCENES"),
            victi_scenes: var("VICTI_SCENES"),
            exe: std::env::current_exe().ok(),
            data_home: var("XDG_DATA_HOME"),
            home: var("HOME"),
            data_dirs: std::env::var("XDG_DATA_DIRS").ok().filter(|v| !v.is_empty()),
        }
    }
}

/// One place to look, and why it is looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub dir: PathBuf,
    pub from: &'static str,
    /// Taken even without the marker.
    pub explicit: bool,
}

/// Every place to look, in order.
pub fn candidates(s: &Sources) -> Vec<Candidate> {
    let mut out = Vec::new();
    let mut push = |dir: PathBuf, from: &'static str, explicit: bool| {
        if !out.iter().any(|c: &Candidate| c.dir == dir) {
            out.push(Candidate { dir, from, explicit });
        }
    };
    if let Some(d) = &s.flag {
        push(d.clone(), "--scenes", true);
    }
    if let Some(d) = &s.metator_scenes {
        push(d.clone(), "METATOR_SCENES", true);
    }
    if let Some(d) = &s.victi_scenes {
        push(d.clone(), "VICTI_SCENES", false);
    }
    // PREFIX/bin/metator → PREFIX/share/victi/scenes.
    if let Some(prefix) = s
        .exe
        .as_deref()
        .and_then(Path::parent)
        .filter(|bin| bin.file_name().is_some_and(|n| n == "bin"))
        .and_then(Path::parent)
    {
        push(prefix.join("share/victi/scenes"), "next to the binary", false);
    }
    let data_home = s
        .data_home
        .clone()
        .or_else(|| s.home.as_ref().map(|h| h.join(".local/share")));
    if let Some(d) = data_home {
        push(d.join("victi/scenes"), "XDG_DATA_HOME", false);
    }
    let dirs = s.data_dirs.as_deref().unwrap_or("/usr/local/share:/usr/share");
    for d in dirs.split(':').filter(|d| !d.is_empty()) {
        push(Path::new(d).join("victi/scenes"), "XDG_DATA_DIRS", false);
    }
    out
}

/// What the lookup found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// The scenes are here.
    At(Candidate),
    /// Named explicitly, but without the frame scene.
    Incomplete(Candidate),
    /// Nowhere: every place looked at.
    Nowhere(Vec<PathBuf>),
}

/// Looks, with `has` telling whether a file exists.
pub fn find_with(s: &Sources, has: impl Fn(&Path) -> bool) -> Found {
    let all = candidates(s);
    for c in &all {
        let complete = has(&c.dir.join(MARKER));
        if complete {
            return Found::At(c.clone());
        }
        if c.explicit {
            return Found::Incomplete(c.clone());
        }
    }
    Found::Nowhere(all.into_iter().map(|c| c.dir).collect())
}

/// Looks on disk.
pub fn find(s: &Sources) -> Found {
    find_with(s, Path::is_file)
}
