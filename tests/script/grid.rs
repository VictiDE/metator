//! The shipped example `scripts/examples/grid.luau` is the built-in grid
//! (`src/layout/grid.rs`) written in Luau: the same rectangles, gaps
//! included, and so the same neighbours, on random inputs.

use metator::geom::Rect;
use metator::layout::{self, Direction, Kind, LayoutParams};

use super::{Rng, attach, scripts, w};

pub const GRID: &str = include_str!("../../scripts/examples/grid.luau");

#[test]
fn the_scripted_grid_is_the_rust_grid() {
    let s = scripts(&[("grid", GRID)]);
    let mut rng = Rng(0x5eed);
    for round in 0..300 {
        let params = LayoutParams {
            gap: rng.below(25) as f64,
            outer_gap: rng.below(30) as f64,
            ..LayoutParams::default()
        };
        let n = 1 + rng.below(30) as usize;
        let area = Rect::new(
            rng.range(-2000.0, 2000.0).round(),
            rng.range(-1000.0, 1000.0).round(),
            rng.range(800.0, 5000.0).round(),
            rng.range(600.0, 3000.0).round(),
        );
        let mut rust = layout::make(Kind::Grid, &params);
        let mut script = layout::make(Kind::script("script-grid"), &params);
        attach(script.as_mut(), &s);
        for i in 0..n as u64 {
            rust.insert(w(i + 1));
            script.insert(w(i + 1));
        }
        let active = w(1 + rng.below(n as u64));
        rust.set_active(active);
        script.set_active(active);
        let a = rust.arrange(area, 0.0);
        let b = script.arrange(area, 0.0);
        assert_eq!(a.tiles.len(), b.tiles.len());
        for (x, y) in a.tiles.iter().zip(&b.tiles) {
            assert_eq!(x.window, y.window);
            let r = (x.rect, y.rect);
            let close = |p: f64, q: f64| (p - q).abs() < 1e-9;
            assert!(
                close(r.0.x, r.1.x) && close(r.0.y, r.1.y) && close(r.0.w, r.1.w) && close(r.0.h, r.1.h),
                "round {round}, {n} windows in {area:?}: rust {:?}, script {:?}",
                r.0,
                r.1
            );
        }
        assert_eq!(a.hidden, b.hidden);
        for d in [Direction::Left, Direction::Right, Direction::Up, Direction::Down] {
            assert_eq!(
                rust.neighbour(active, d),
                script.neighbour(active, d),
                "round {round}: {d:?}"
            );
        }
    }
    assert!(
        s.take_notices()
            .iter()
            .all(|n| n.level != metator::script::Level::Warning),
        "nothing clamped"
    );
}
