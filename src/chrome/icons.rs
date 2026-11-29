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

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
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
///
/// The lookup reads icon theme folders, a few hundred of them, again for a
/// name not found (at most every 5 s): measured on the test machine under
/// load, 20 ms to 1.6 s each. That never happens on metator's thread:
/// [`Finder::in_background`] looks names up on a thread of its own
/// (`metator-icons`); a name asked for the first time is answered `None` (the
/// scene shows the letter), and once found the main loop is woken
/// (`wake`) and the next update asks again and gets it. [`Finder::new`]
/// looks up on the caller's thread (tests).
#[derive(Default)]
pub struct Finder {
    by_name: HashMap<String, Found>,
    by_app: HashMap<String, Found>,
    background: Option<Background>,
}

impl std::fmt::Debug for Finder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Finder")
            .field("by_name", &self.by_name)
            .field("by_app", &self.by_app)
            .field("background", &self.background.is_some())
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Which {
    Name,
    App,
}

type Answers = Arc<Mutex<Vec<(Which, String, Option<String>)>>>;

struct Background {
    ask: std::sync::mpsc::Sender<(Which, String)>,
    answers: Answers,
    asked: HashSet<(Which, String)>,
}

#[derive(Debug, Clone)]
enum Found {
    At(String),
    Missing(Instant),
}

fn look(which: Which, key: &str) -> Option<String> {
    let of = match which {
        Which::Name => IconOf::Name(key),
        Which::App => IconOf::AppId(key),
    };
    pleamar::embed::icon(of, SIZE, SCALE).map(|p| p.to_string_lossy().into_owned())
}

fn remember(cache: &mut HashMap<String, Found>, key: &str, found: &Option<String>) {
    cache.insert(
        key.to_owned(),
        match found {
            Some(path) => Found::At(path.clone()),
            None => Found::Missing(Instant::now()),
        },
    );
}

impl Finder {
    /// Looks up on the caller's thread.
    pub fn new() -> Finder {
        Finder::default()
    }

    /// Looks up on a thread of its own; `wake` is called when an answer
    /// came (the main loop then asks again).
    pub fn in_background(wake: impl Fn() + Send + 'static) -> Finder {
        let (ask, asks) = std::sync::mpsc::channel::<(Which, String)>();
        let answers: Answers = Arc::default();
        let into = answers.clone();
        let spawned = std::thread::Builder::new().name("metator-icons".into()).spawn(move || {
            for (which, key) in asks {
                let found = look(which, &key);
                into.lock().unwrap_or_else(|p| p.into_inner()).push((which, key, found));
                wake();
            }
        });
        let background = match spawned {
            Ok(_) => Some(Background {
                ask,
                answers,
                asked: HashSet::new(),
            }),
            Err(e) => {
                tracing::warn!("icons: looked up on the main thread ({e})");
                None
            }
        };
        Finder {
            background,
            ..Finder::default()
        }
    }

    /// Takes in what the background thread found.
    fn take_answers(&mut self) {
        let Some(b) = &mut self.background else {
            return;
        };
        let answers = std::mem::take(&mut *b.answers.lock().unwrap_or_else(|p| p.into_inner()));
        for (which, key, found) in answers {
            b.asked.remove(&(which, key.clone()));
            let cache = match which {
                Which::Name => &mut self.by_name,
                Which::App => &mut self.by_app,
            };
            remember(cache, &key, &found);
        }
    }

    fn find(&mut self, which: Which, key: &str) -> Option<String> {
        if key.is_empty() {
            return None;
        }
        self.take_answers();
        let cache = match which {
            Which::Name => &mut self.by_name,
            Which::App => &mut self.by_app,
        };
        match cache.get(key) {
            Some(Found::At(path)) => return Some(path.clone()),
            Some(Found::Missing(at)) if at.elapsed() < RETRY => return None,
            _ => {}
        }
        match &mut self.background {
            Some(b) => {
                if b.asked.insert((which, key.to_owned())) && b.ask.send((which, key.to_owned())).is_err() {
                    b.asked.remove(&(which, key.to_owned()));
                }
                // Until it is answered: what was known before, if anything.
                None
            }
            None => {
                let found = look(which, key);
                remember(cache, key, &found);
                found
            }
        }
    }

    /// The file of an icon a window names (a theme's name, or a picture's
    /// path), if there is one. A window may name an icon nothing installs
    /// (foot names its app id).
    pub fn icon(&mut self, name: &str) -> Option<String> {
        self.find(Which::Name, name)
    }

    /// The file of the icon the desktop entry of an app id names (by file
    /// name or `StartupWMClass`), or of the icon named as the app id.
    pub fn for_app(&mut self, app_id: &str) -> Option<String> {
        self.find(Which::App, app_id)
    }
}
