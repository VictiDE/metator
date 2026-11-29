//! A window's icon, as the switcher and the overview show it.
//!
//! In order: the pictures the window gave for itself
//! (`limen_window_v1.icon_image`, written as a PNG in
//! `$XDG_RUNTIME_DIR/metator-icons/`, because a scene reads images from
//! files), the icon name it gave (`limen_window_v1.icon`), the icon of the
//! desktop entry its app id names (`Icon=` of `APP_ID.desktop`, or of the
//! entry whose `StartupWMClass` is the app id), or the app id itself when
//! an icon theme has an icon by that name. A name goes to the scene as it
//! is and the scene runtime looks it up in the icon theme (scaena's lookup:
//! the GTK theme, what it inherits, hicolor). Without any of these the
//! scene shows the app id's first letter ([`letter`]).

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// One picture of a window's icon: a square of `size` pixels, straight
/// (not premultiplied) RGBA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconImage {
    pub size: u32,
    pub scale: i32,
    pub rgba: Vec<u8>,
}

/// Turns the pixels of `icon_image` (premultiplied B, G, R, A, as wl_shm
/// argb8888 on a little-endian machine) into straight RGBA.
pub fn from_argb8888(size: u32, bytes: &[u8]) -> Option<Vec<u8>> {
    let n = (size as usize).checked_mul(size as usize)?.checked_mul(4)?;
    if bytes.len() < n || size == 0 {
        return None;
    }
    let mut out = Vec::with_capacity(n);
    for p in bytes[..n].chunks_exact(4) {
        let (b, g, r, a) = (p[0], p[1], p[2], p[3]);
        let un = |c: u8| -> u8 {
            if a == 0 {
                0
            } else {
                ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8
            }
        };
        out.extend_from_slice(&[un(r), un(g), un(b), a]);
    }
    Some(out)
}

/// The picture to show: the largest one.
pub fn best(images: &[IconImage]) -> Option<&IconImage> {
    images.iter().max_by_key(|i| i.size)
}

/// Writes a picture as a PNG.
pub fn write_png(path: &Path, image: &IconImage) -> std::io::Result<()> {
    let tmp = path.with_extension("png.new");
    {
        let file = std::fs::File::create(&tmp)?;
        let mut w = std::io::BufWriter::new(file);
        let mut encoder = png::Encoder::new(&mut w, image.size, image.size);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
        writer.write_image_data(&image.rgba).map_err(std::io::Error::other)?;
        writer.finish().map_err(std::io::Error::other)?;
        w.flush()?;
    }
    std::fs::rename(&tmp, path)
}

/// The letter shown when there is no icon: the first letter or digit of
/// the app id's last part (`org.kde.dolphin` → `D`), else of the title.
pub fn letter(app_id: &str, title: &str) -> String {
    let last = app_id.rsplit(['.', '/']).find(|p| !p.is_empty()).unwrap_or(app_id);
    last.chars()
        .chain(title.chars())
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

/// Where desktop entries and icons are: `$XDG_DATA_HOME` and each of
/// `$XDG_DATA_DIRS`.
#[derive(Debug, Clone, Default)]
pub struct DataDirs(pub Vec<PathBuf>);

impl DataDirs {
    pub fn from_env() -> DataDirs {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let data_home = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| home.map(|h| h.join(".local/share")));
        let dirs = std::env::var("XDG_DATA_DIRS")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        let mut all: Vec<PathBuf> = data_home.into_iter().collect();
        for d in dirs.split(':').filter(|d| !d.is_empty()) {
            let d = PathBuf::from(d);
            if !all.contains(&d) {
                all.push(d);
            }
        }
        DataDirs(all)
    }
}

/// The `Icon=` of a desktop entry's `[Desktop Entry]` group, and its
/// `StartupWMClass=`.
fn entry_keys(text: &str) -> (Option<String>, Option<String>) {
    let mut inside = false;
    let (mut icon, mut class) = (None, None);
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line == "[Desktop Entry]";
            continue;
        }
        if !inside {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "Icon" => icon = Some(v.trim().to_owned()).filter(|v| !v.is_empty()),
                "StartupWMClass" => class = Some(v.trim().to_owned()),
                _ => {}
            }
        }
    }
    (icon, class)
}

/// Finds icons by app id, remembering what it found.
#[derive(Debug, Default)]
pub struct Finder {
    dirs: DataDirs,
    by_app: HashMap<String, Option<String>>,
    /// `StartupWMClass` → icon, read once from every entry.
    classes: Option<HashMap<String, String>>,
    /// Whether an icon theme has a name.
    names: HashMap<String, bool>,
    /// The themes looked in (the user's GTK theme and what it inherits,
    /// then the usual ones), read once.
    themes: Option<Vec<String>>,
}

impl Finder {
    pub fn new(dirs: DataDirs) -> Finder {
        Finder {
            dirs,
            ..Finder::default()
        }
    }

    /// Whether an icon (a name, or an absolute path) can be shown: the file
    /// exists, or an icon theme the scene runtime looks in has the name. A
    /// window may name an icon nothing installs (foot names its app id).
    pub fn exists(&mut self, icon: &str) -> bool {
        if icon.is_empty() {
            return false;
        }
        if icon.starts_with('/') {
            return Path::new(icon).is_file();
        }
        if let Some(found) = self.names.get(icon) {
            return *found;
        }
        let found = self.in_a_theme(icon);
        self.names.insert(icon.to_owned(), found);
        found
    }

    /// The icon (a name, or an absolute path) the desktop entry of an app id
    /// names, or the app id when an icon theme or pixmaps has it.
    pub fn for_app(&mut self, app_id: &str) -> Option<String> {
        if app_id.is_empty() {
            return None;
        }
        if let Some(found) = self.by_app.get(app_id) {
            return found.clone();
        }
        let found = self.look(app_id);
        self.by_app.insert(app_id.to_owned(), found.clone());
        found
    }

    fn look(&mut self, app_id: &str) -> Option<String> {
        let names = [app_id.to_owned(), app_id.to_lowercase()];
        for d in &self.dirs.0 {
            for n in &names {
                let path = d.join("applications").join(format!("{n}.desktop"));
                if let Ok(text) = std::fs::read_to_string(&path)
                    && let (Some(icon), _) = entry_keys(&text)
                {
                    return Some(icon);
                }
            }
        }
        if self.classes.is_none() {
            let mut classes = HashMap::new();
            for d in &self.dirs.0 {
                let Ok(entries) = std::fs::read_dir(d.join("applications")) else {
                    continue;
                };
                for e in entries.flatten() {
                    let path = e.path();
                    if path.extension().is_none_or(|x| x != "desktop") {
                        continue;
                    }
                    if let Ok(text) = std::fs::read_to_string(&path)
                        && let (Some(icon), Some(class)) = entry_keys(&text)
                    {
                        classes.entry(class).or_insert(icon);
                    }
                }
            }
            self.classes = Some(classes);
        }
        if let Some(icon) = self.classes.as_ref().and_then(|c| c.get(app_id)) {
            return Some(icon.clone());
        }
        self.exists(app_id).then(|| app_id.to_owned())
    }

    /// The themes to look in, as scaena's lookup has them: the GTK theme,
    /// what it inherits, then hicolor and a few common ones.
    fn themes(&mut self) -> Vec<String> {
        if let Some(t) = &self.themes {
            return t.clone();
        }
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
        let key = |text: &str, section: &str, key: &str| -> Option<String> {
            let mut inside = false;
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    inside = line == format!("[{section}]");
                } else if inside
                    && let Some((k, v)) = line.split_once('=')
                    && k.trim() == key
                {
                    return Some(v.trim().to_owned());
                }
            }
            None
        };
        let mut queue: Vec<String> = ["gtk-4.0", "gtk-3.0"]
            .iter()
            .filter_map(|g| {
                config
                    .as_ref()
                    .and_then(|c| std::fs::read_to_string(c.join(g).join("settings.ini")).ok())
            })
            .find_map(|t| key(&t, "Settings", "gtk-icon-theme-name"))
            .into_iter()
            .collect();
        let mut themes: Vec<String> = Vec::new();
        while let Some(theme) = queue.pop() {
            if themes.contains(&theme) || themes.len() > 16 {
                continue;
            }
            let parents = self
                .dirs
                .0
                .iter()
                .find_map(|d| std::fs::read_to_string(d.join("icons").join(&theme).join("index.theme")).ok())
                .and_then(|t| key(&t, "Icon Theme", "Inherits"))
                .unwrap_or_default();
            themes.push(theme);
            queue.extend(
                parents
                    .split(',')
                    .map(|p| p.trim().to_owned())
                    .filter(|p| !p.is_empty())
                    .rev(),
            );
        }
        for t in ["hicolor", "Papirus", "Papirus-Dark", "Adwaita", "breeze", "breeze-dark"] {
            if !themes.iter().any(|x| x == t) {
                themes.push(t.into());
            }
        }
        self.themes = Some(themes.clone());
        themes
    }

    /// Whether an icon theme (in its folders two levels down: `48x48/apps`
    /// or `apps/48`) or a pixmaps folder has an icon by this name.
    fn in_a_theme(&mut self, name: &str) -> bool {
        let themes = self.themes();
        let mut roots: Vec<PathBuf> = self.dirs.0.iter().map(|d| d.join("icons")).collect();
        if let Some(home) = std::env::var_os("HOME") {
            roots.push(PathBuf::from(home).join(".icons"));
        }
        for d in &self.dirs.0 {
            for ext in ["png", "svg", "xpm"] {
                if d.join("pixmaps").join(format!("{name}.{ext}")).is_file() {
                    return true;
                }
            }
        }
        for root in &roots {
            for theme in &themes {
                let Ok(first) = std::fs::read_dir(root.join(theme)) else {
                    continue;
                };
                for a in first.flatten() {
                    let Ok(second) = std::fs::read_dir(a.path()) else {
                        continue;
                    };
                    for b in second.flatten() {
                        let dir = b.path();
                        if ["svg", "png"]
                            .iter()
                            .any(|ext| dir.join(format!("{name}.{ext}")).is_file())
                        {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}
