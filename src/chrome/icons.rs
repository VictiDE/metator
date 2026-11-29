//! A window's icon, as the switcher and the overview show it.
//!
//! In order: the pictures the window gave for itself
//! (`limen_window_v1.icon_image`, written as a PNG in
//! `$XDG_RUNTIME_DIR/metator-icons/`, because a scene reads images from
//! files), the icon name it gave (`limen_window_v1.icon`), the icon of the
//! desktop entry its app id names (`Icon=` of `APP_ID.desktop`, or of the
//! entry whose `StartupWMClass` is the app id), or the app id itself when
//! an icon theme has an icon by that name. Names are looked up with the
//! scene runtime's own lookup (`pleamar::embed::icon`: the GTK theme, what it
//! inherits, hicolor, pixmaps), and the scene is given the file it found.
//! Without any of these the scene shows the app id's first letter
//! ([`letter`]).

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use pleamar::embed::IconOf;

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

/// The size icons are looked up for: the overview's and the switcher's
/// icons at up to twice their size on a scaled output, so the picture found
/// is never blown up.
const SIZE: u32 = 48;
const SCALE: f32 = 2.0;

/// How long a name that was not found is not asked for again (scaena reads
/// the folders again for a miss at most this often anyway): a program
/// installed meanwhile gets its icon.
const RETRY: Duration = Duration::from_secs(5);

/// Finds icons by name and by app id with scaena's lookup, remembering what
/// it found: the lookup reads files, and the switcher asks for every window
/// on every update.
#[derive(Debug, Default)]
pub struct Finder {
    by_name: HashMap<String, Found>,
    by_app: HashMap<String, Found>,
}

#[derive(Debug, Clone)]
enum Found {
    At(String),
    Missing(Instant),
}

fn cached(
    cache: &mut HashMap<String, Found>,
    key: &str,
    look: impl FnOnce() -> Option<std::path::PathBuf>,
) -> Option<String> {
    if key.is_empty() {
        return None;
    }
    match cache.get(key) {
        Some(Found::At(path)) => return Some(path.clone()),
        Some(Found::Missing(at)) if at.elapsed() < RETRY => return None,
        _ => {}
    }
    let found = look().map(|p| p.to_string_lossy().into_owned());
    cache.insert(
        key.to_owned(),
        match &found {
            Some(path) => Found::At(path.clone()),
            None => Found::Missing(Instant::now()),
        },
    );
    found
}

impl Finder {
    pub fn new() -> Finder {
        Finder::default()
    }

    /// The file of an icon a window names (a theme's name, or a picture's
    /// path), if there is one. A window may name an icon nothing installs
    /// (foot names its app id).
    pub fn icon(&mut self, name: &str) -> Option<String> {
        cached(&mut self.by_name, name, || {
            pleamar::embed::icon(IconOf::Name(name), SIZE, SCALE)
        })
    }

    /// The file of the icon the desktop entry of an app id names (by file
    /// name or `StartupWMClass`), or of the icon named as the app id.
    pub fn for_app(&mut self, app_id: &str) -> Option<String> {
        cached(&mut self.by_app, app_id, || {
            pleamar::embed::icon(IconOf::AppId(app_id), SIZE, SCALE)
        })
    }
}
