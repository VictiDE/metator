//! The scripts (`src/script/`): the sandbox and its budgets, what a
//! scripted layout returns made safe, the shipped grid against the Rust
//! one, scripted layouts, rules and hooks through the model, the API
//! against its type definitions and documentation. Pure: no compositor.

mod api;
mod bench;
mod grid;
mod hooks;
mod layouts;
mod plugins;
mod sandbox;
mod validate;

use metator::geom::{IRect, Rect};
use metator::layout::{Env, Layout, LayoutParams};
use metator::model::{Input, Mode, Model, OutputId, WindowId};
use metator::script::{Level, Notice, Scripts, Settings};

pub const SCREEN: IRect = IRect::new(0, 0, 1920, 1080);

pub fn w(n: u64) -> WindowId {
    WindowId(n)
}

/// The default settings with `eval` on (the sandbox tests run code).
pub fn settings() -> Settings {
    Settings {
        eval: true,
        ..Settings::default()
    }
}

pub fn scripts(texts: &[(&str, &str)]) -> Scripts {
    Scripts::from_texts(settings(), texts)
}

/// A model with one 1920 × 1080 output and these scripts.
pub fn model(scripts: &Scripts) -> Model {
    let mut model = Model::new(Mode::Scrolling, LayoutParams::default());
    model.set_scripts(Some(scripts.clone()));
    model.apply(Input::OutputAdded {
        id: OutputId(1),
        key: "DP-1".into(),
        area: SCREEN,
    });
    model
}

/// Every notice with this level so far.
pub fn notices(scripts: &Scripts, level: Level) -> Vec<Notice> {
    scripts
        .take_notices()
        .into_iter()
        .filter(|n| n.level == level)
        .collect()
}

/// Gives a layout made outside a model its scripts.
pub fn attach(layout: &mut dyn Layout, scripts: &Scripts) {
    let facts = |_: WindowId| None;
    layout.prepare(&Env {
        facts: &facts,
        scripts: Some(scripts),
    });
}

/// A small deterministic random source (xorshift).
pub struct Rng(pub u64);

impl Rng {
    pub fn bits(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.bits() % n.max(1)
    }

    pub fn unit(&mut self) -> f64 {
        (self.bits() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }
}

/// Whether a rectangle is finite and inside the area (half a pixel of
/// slack for rounding).
pub fn inside(r: Rect, area: Rect) -> bool {
    [r.x, r.y, r.w, r.h].iter().all(|v| v.is_finite())
        && r.w >= 1.0 - 1e-9
        && r.h >= 1.0 - 1e-9
        && r.x >= area.x - 0.5
        && r.y >= area.y - 0.5
        && r.x + r.w <= area.x + area.w + 0.5
        && r.y + r.h <= area.y + area.h + 0.5
}
