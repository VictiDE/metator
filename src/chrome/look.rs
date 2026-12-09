//! The applied look's style on the scenes metator draws.
//!
//! A look restyles VictiDE's design system with its `[style]` tables
//! (victi-session's docs/looks.md, §1): values of `lib/tokens.scn`,
//! `lib/theme.scn`, `lib/glass.scn` and `lib/materials.scn`, written into a
//! copy of the scenes (victi-config's `look::style`). The shell, the lock
//! and the portal's pickers draw such a copy; so does metator: the window
//! frames, the window menu, the switcher, the overview and the drop hint
//! are drawn from a private copy of the scene root's `wm/` and `lib/`
//! with the look's style written in (the `frame_*`, `sw_*` and `menu_*`
//! tokens are theirs), and from the installed scenes when the look has no
//! style. When the look changes (victi.toml's `[look] id`, or a look
//! updated under the same id, which the shell says with `set-palette`),
//! the copy is made again and every part starts again on it.
//!
//! Anything that goes wrong leaves the installed scenes: a look never
//! takes the frames away.

use std::path::{Path, PathBuf};

use victi_config::look;
pub use victi_config::look::manifest::Style;

/// What a look id's style is, if it has one: how metator finds it (the
/// installed looks by default; tests give their own).
pub type StyleOf = Box<dyn Fn(&str) -> Option<Style> + Send>;

/// The style of the installed look of this id: `None` for a look without
/// one (VictiDE's own), and for a look that cannot be read (said in the
/// log).
pub fn installed_style(id: &str) -> Option<Style> {
    if id.is_empty() {
        return None;
    }
    match look::find(id) {
        Ok(l) => Some(l.manifest.style).filter(has_scene_values),
        Err(e) => {
            tracing::warn!("chrome: the look \"{id}\" is not read ({e}): the scenes as installed");
            None
        }
    }
}

/// Whether a style writes anything into the scenes' files.
pub fn has_scene_values(s: &Style) -> bool {
    !(s.tokens.is_empty() && s.glass.is_empty() && s.theme.is_empty() && s.materials.is_empty() && s.colors.is_empty())
}

/// What a style writes, to tell one from another.
pub fn fingerprint(style: &Style) -> String {
    match look::style::overrides(style) {
        Ok(o) => format!("{o:?}"),
        Err(e) => format!("error: {e}"),
    }
}

/// The scene root's `wm/` and `lib/` copied into `dest` (made afresh), the
/// style written in.
pub fn prepare(root: &Path, dest: &Path, style: &Style) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(dest);
    for part in ["wm", "lib"] {
        copy_dir(&root.join(part), &dest.join(part)).map_err(|e| format!("{part}/: {e}"))?;
    }
    look::style::apply_to_tree(dest, style)
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_dir(&path, &target)?;
        } else if kind.is_file() || (kind.is_symlink() && std::fs::metadata(&path).is_ok_and(|m| m.is_file())) {
            // A file, or a link to one: its contents.
            std::fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

/// Where the scenes are read from: the installed root, or a restyled copy
/// of it in a private folder of metator's.
#[derive(Debug)]
pub struct Roots {
    installed: PathBuf,
    /// The folder the copies go in (made when first needed, removed with
    /// this).
    base: PathBuf,
    /// The copy in use and the style written into it.
    current: Option<(PathBuf, String)>,
    made: u32,
}

impl Roots {
    pub fn new(installed: PathBuf) -> Roots {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        Roots {
            installed,
            base: runtime.join(format!("metator-look-{}", std::process::id())),
            current: None,
            made: 0,
        }
    }

    /// The root the scenes are read from now.
    pub fn root(&self) -> &Path {
        self.current.as_ref().map_or(&self.installed, |(p, _)| p)
    }

    /// Takes a look's style (`None`: the installed scenes). Whether the
    /// root changed: the scenes must be read again.
    pub fn set(&mut self, style: Option<&Style>) -> bool {
        let Some(style) = style.filter(|s| has_scene_values(s)) else {
            return self.drop_copy();
        };
        let print = fingerprint(style);
        if self.current.as_ref().is_some_and(|(_, p)| *p == print) {
            return false;
        }
        self.made += 1;
        let dest = self.base.join(format!("{}", self.made));
        let made = std::fs::create_dir_all(&self.base)
            .map_err(|e| format!("{}: {e}", self.base.display()))
            .and_then(|()| {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&self.base, std::fs::Permissions::from_mode(0o700));
                prepare(&self.installed, &dest, style)
            });
        match made {
            Ok(()) => {
                tracing::info!("chrome: the scenes in the look's style, from {}", dest.display());
                if let Some((old, _)) = self.current.replace((dest, print)) {
                    let _ = std::fs::remove_dir_all(old);
                }
                true
            }
            Err(e) => {
                tracing::warn!("chrome: the look's style is not drawn ({e}); the scenes as installed");
                let _ = std::fs::remove_dir_all(&dest);
                self.drop_copy()
            }
        }
    }

    fn drop_copy(&mut self) -> bool {
        match self.current.take() {
            Some((old, _)) => {
                let _ = std::fs::remove_dir_all(old);
                true
            }
            None => false,
        }
    }
}

impl Drop for Roots {
    fn drop(&mut self) {
        if self.current.is_some() || self.made > 0 {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(dir: &Path) {
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::create_dir_all(dir.join("wm/frame")).unwrap();
        std::fs::write(
            dir.join("lib/tokens.scn"),
            "language 0.9\nlibrary Tokens {\n    let frame_radius_top = 12   // top\n    let frame_radius_bottom = 12\n}\n",
        )
        .unwrap();
        for f in ["theme.scn", "glass.scn", "materials.scn"] {
            std::fs::write(dir.join("lib").join(f), "language 0.9\n").unwrap();
        }
        std::fs::write(dir.join("wm/frame/frame.scn"), "frame\n").unwrap();
    }

    fn style(pairs: &[(&str, i64)]) -> Style {
        let mut s = Style::default();
        for (k, v) in pairs {
            s.tokens.insert((*k).to_owned(), toml::Value::Integer(*v));
        }
        s
    }

    #[test]
    fn a_style_is_drawn_from_a_copy_and_none_from_the_installed_scenes() {
        let installed = std::env::temp_dir().join(format!("metator-look-test-{}-a", std::process::id()));
        let _ = std::fs::remove_dir_all(&installed);
        tree(&installed);
        let mut roots = Roots::new(installed.clone());
        roots.base = installed.with_extension("copies");
        assert_eq!(roots.root(), installed);
        assert!(!roots.set(None), "no style: nothing to read again");
        assert!(!roots.set(Some(&Style::default())), "an empty style is none");

        let planum = style(&[("frame_radius_top", 3), ("frame_radius_bottom", 0)]);
        assert!(roots.set(Some(&planum)));
        let copy = roots.root().to_owned();
        assert_ne!(copy, installed);
        let tokens = std::fs::read_to_string(copy.join("lib/tokens.scn")).unwrap();
        assert!(tokens.contains("let frame_radius_top = 3   // top"), "{tokens}");
        assert!(tokens.contains("let frame_radius_bottom = 0"));
        assert_eq!(
            std::fs::read_to_string(copy.join("wm/frame/frame.scn")).unwrap(),
            "frame\n"
        );
        // The installed scenes are left alone.
        assert!(
            std::fs::read_to_string(installed.join("lib/tokens.scn"))
                .unwrap()
                .contains("frame_radius_top = 12")
        );
        assert!(!roots.set(Some(&planum)), "the same style: nothing changes");

        // Another style: a new copy, the old one gone.
        assert!(roots.set(Some(&style(&[("frame_radius_top", 6)]))));
        assert!(!copy.exists());
        // A value the scenes do not have: the installed scenes.
        assert!(roots.set(Some(&style(&[("no_such_token", 1)]))));
        assert_eq!(roots.root(), installed);
        // And back to none.
        assert!(roots.set(Some(&planum)));
        assert!(roots.set(None));
        assert_eq!(roots.root(), installed);
        let base = roots.base.clone();
        drop(roots);
        assert!(!base.exists(), "the copies go with metator");
        let _ = std::fs::remove_dir_all(&installed);
    }

    #[test]
    fn a_look_that_is_not_there_has_no_style() {
        assert!(installed_style("").is_none());
        assert!(installed_style("not a look id").is_none());
    }
}
