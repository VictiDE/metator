//! The state file a restarted metator takes back what windows' tags cannot
//! hold from (`model::resume`): `$XDG_RUNTIME_DIR/metator-<display>.state`,
//! named by the compositor's client socket as the shell's socket is
//! (`metator-<display>.sock`).
//!
//! ```json
//! {"version": 1, "display": "wayland-1", "session": "64769:2817:1764470000123456789",
//!  "state": {"mode": "tiling", "focused_output": "DP-1", "outputs": [...]}}
//! ```
//!
//! - **Private**: made with mode 0600, in the runtime directory (0700).
//! - **Atomic**: written to a temporary file beside it, then renamed over
//!   it, so a metator that starts while one is written reads the old file
//!   or the new one, never half of one.
//! - **Versioned**: a file of another version is not read.
//! - **Of this session only**: `session` is the identity of the
//!   compositor's socket file (device, inode, modification time): a
//!   compositor that binds the socket makes it anew, so the file of an
//!   earlier compositor on the same socket name (a runtime directory that
//!   outlived its session) is not taken for this one's.
//! - A file that cannot be read, does not parse, or is of another version,
//!   display or session is ignored (logged) and written over at the next
//!   change.
//!
//! The connection writes it a moment after the state changes
//! (`DEBOUNCE`), not after every update.

use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::model::Resume;

/// The version this metator writes and reads.
pub const VERSION: u32 = 1;

/// How long after a change the file is written: changes that come in a
/// burst (a drag, a key held) are written once.
pub const DEBOUNCE: Duration = Duration::from_millis(250);

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    display: String,
    session: Option<String>,
    state: Resume,
}

/// Where the state file is and which session it is for.
#[derive(Debug, Clone, PartialEq)]
pub struct ResumeFile {
    pub path: PathBuf,
    pub display: String,
    pub session: Option<String>,
}

/// Why a file was not taken.
#[derive(Debug, PartialEq)]
pub enum Refused {
    Missing,
    Unreadable(String),
    Unparsable(String),
    Version(u32),
    OtherDisplay(String),
    OtherSession,
}

impl ResumeFile {
    /// The file of the compositor whose client socket is `display`, in
    /// the runtime directory `runtime`; its session is the socket file's
    /// identity there (none if it cannot be read: a socket handed over
    /// without a file).
    pub fn for_display(runtime: &Path, display: &str) -> Option<ResumeFile> {
        let name = Path::new(display).file_name()?.to_str()?;
        let name = name.strip_suffix("-wm").unwrap_or(name);
        if name.is_empty() {
            return None;
        }
        let socket = if Path::new(display).is_absolute() {
            Path::new(display).with_file_name(name)
        } else {
            runtime.join(name)
        };
        Some(ResumeFile {
            path: runtime.join(format!("metator-{name}.state")),
            display: name.to_owned(),
            session: session_of(&socket),
        })
    }

    /// What the file says, if it is this session's.
    pub fn read(&self) -> Result<Resume, Refused> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Refused::Missing),
            Err(e) => return Err(Refused::Unreadable(e.to_string())),
        };
        // The version first, so a file of another version is said as such
        // even when its layout differs.
        #[derive(Deserialize)]
        struct Versioned {
            version: u32,
        }
        let version = serde_json::from_str::<Versioned>(&text)
            .map_err(|e| Refused::Unparsable(e.to_string()))?
            .version;
        if version != VERSION {
            return Err(Refused::Version(version));
        }
        let file: File = serde_json::from_str(&text).map_err(|e| Refused::Unparsable(e.to_string()))?;
        if file.display != self.display {
            return Err(Refused::OtherDisplay(file.display));
        }
        if file.session != self.session {
            return Err(Refused::OtherSession);
        }
        Ok(file.state)
    }

    /// [`ResumeFile::read`], with what was refused logged.
    pub fn load(&self) -> Option<Resume> {
        match self.read() {
            Ok(state) => {
                tracing::info!("state of the previous metator taken from {}", self.path.display());
                Some(state)
            }
            Err(Refused::Missing) => None,
            Err(why) => {
                tracing::info!("state file {} not taken: {why:?}", self.path.display());
                None
            }
        }
    }

    /// Writes the file: a private temporary file beside it, renamed over
    /// it.
    pub fn write(&self, state: &Resume) -> std::io::Result<()> {
        let file = File {
            version: VERSION,
            display: self.display.clone(),
            session: self.session.clone(),
            state: state.clone(),
        };
        let text = serde_json::to_vec(&file).map_err(std::io::Error::other)?;
        let mut tmp = self.path.clone().into_os_string();
        tmp.push(format!(".{}.tmp", std::process::id()));
        let tmp = PathBuf::from(tmp);
        let result = (|| {
            let mut out = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            out.write_all(&text)?;
            out.sync_data()?;
            drop(out);
            std::fs::rename(&tmp, &self.path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }
}

/// The identity of a compositor's socket file: its device, inode and
/// modification time, which a compositor that binds the socket makes anew.
pub fn session_of(socket: &Path) -> Option<String> {
    let meta = std::fs::metadata(socket).ok()?;
    Some(format!(
        "{}:{}:{}{:09}",
        meta.dev(),
        meta.ino(),
        meta.mtime(),
        meta.mtime_nsec()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("metator-resume-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn state() -> Resume {
        Resume {
            mode: Some(crate::model::Mode::Stacking),
            arrangement: Some(crate::model::Mode::Scrolling),
            focused_output: Some("DP-1".into()),
            outputs: Vec::new(),
        }
    }

    #[test]
    fn a_file_comes_back_as_it_was_written_private() {
        let d = dir("roundtrip");
        std::fs::write(d.join("wayland-1"), "").unwrap();
        let f = ResumeFile::for_display(&d, "wayland-1-wm").unwrap();
        assert_eq!(f.path, d.join("metator-wayland-1.state"));
        assert_eq!(f.display, "wayland-1");
        assert!(f.session.is_some());
        assert_eq!(f.read(), Err(Refused::Missing));
        f.write(&state()).unwrap();
        assert_eq!(f.read(), Ok(state()));
        let mode = std::fs::metadata(&f.path).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // Nothing left beside it.
        let names: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Shares, weights and scrolls come back to the last bit: a column's
    /// share of 0.38749999999999996 came back 0.3875 when serde_json read
    /// floats without its `float_roundtrip` feature (a pixel's worth on a
    /// wide enough output; `regressions::a_restart_keeps_a_resized_column_width_on_a_scaled_output`).
    #[test]
    fn floats_come_back_to_the_last_bit() {
        use crate::model::resume::{OutputResume, Stashed, StashedWindow, WsResume};
        let d = dir("floats");
        std::fs::write(d.join("wayland-1"), "").unwrap();
        let f = ResumeFile::for_display(&d, "wayland-1").unwrap();
        // Floats of 17 digits (beyond serde_json's exact fast path), as
        // arithmetic leaves them, and the ends of the range.
        let long = [
            0.38749999999999996,
            0.1 + 0.2,
            1.0 / 3.0,
            2.0 / 3.0,
            -12.499999999999998,
            5e-324,
            f64::MAX,
        ];
        let mut s = state();
        s.outputs.push(OutputResume {
            key: "DP-1".into(),
            workspaces: vec![WsResume {
                before_max: long.iter().map(|v| ("w".to_owned(), *v)).collect(),
                stash: long
                    .iter()
                    .map(|v| Stashed {
                        layout: "columns".into(),
                        shape: None,
                        scroll: *v,
                        windows: vec![StashedWindow {
                            id: "w".into(),
                            column: 0,
                            row: 0,
                            width: Some(*v),
                            weight: *v,
                            tabbed: false,
                            column_active: false,
                            active: false,
                        }],
                    })
                    .collect(),
                ..WsResume::default()
            }],
            ..OutputResume::default()
        });
        f.write(&s).unwrap();
        let back = f.read().unwrap();
        let bits = |r: &Resume| -> Vec<u64> {
            let ws = &r.outputs[0].workspaces[0];
            ws.before_max
                .iter()
                .map(|(_, v)| *v)
                .chain(
                    ws.stash
                        .iter()
                        .flat_map(|st| [st.scroll, st.windows[0].width.unwrap(), st.windows[0].weight]),
                )
                .map(f64::to_bits)
                .collect()
        };
        assert_eq!(bits(&back), bits(&s));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_of_another_session_version_or_display_or_garbage_is_not_taken() {
        let d = dir("refused");
        std::fs::write(d.join("wayland-1"), "").unwrap();
        let f = ResumeFile::for_display(&d, "wayland-1").unwrap();
        f.write(&state()).unwrap();
        // The compositor bound its socket anew: another session.
        std::thread::sleep(Duration::from_millis(20));
        std::fs::remove_file(d.join("wayland-1")).unwrap();
        std::fs::write(d.join("wayland-1"), "").unwrap();
        let again = ResumeFile::for_display(&d, "wayland-1").unwrap();
        assert_ne!(again.session, f.session);
        assert_eq!(again.read(), Err(Refused::OtherSession));
        // Another display's file under this name.
        let other = ResumeFile {
            display: "wayland-2".into(),
            ..f.clone()
        };
        assert!(matches!(other.read(), Err(Refused::OtherDisplay(_))));
        // Another version.
        std::fs::write(&f.path, r#"{"version": 99, "whatever": true}"#).unwrap();
        assert_eq!(f.read(), Err(Refused::Version(99)));
        // Garbage, half a file.
        for text in ["", "{", "not json", r#"{"version": 1, "display": "wayland-1"}"#] {
            std::fs::write(&f.path, text).unwrap();
            assert!(matches!(f.read(), Err(Refused::Unparsable(_))), "{text:?}");
            assert_eq!(f.load(), None);
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
