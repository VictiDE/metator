//! The layouts on their own: random operations, then what an arrangement
//! must be (I-L*), a grid against a plain reference, arrangements scaled
//! by two, removing what was just inserted, converting between layouts.

use metator::geom::{PointF, Rect};
use metator::layout::{self, Arrangement, Kind, Layout, LayoutParams, Message, grid};
use metator::model::WindowId;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

use super::arb;
use super::config;

#[derive(Debug, Clone)]
pub enum Op {
    Insert,
    Remove(usize),
    SetActive(usize),
    Message(Message),
    Maximize(Vec<usize>),
    Drop(usize, f64, f64),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        5 => Just(Op::Insert),
        2 => (0..32usize).prop_map(Op::Remove),
        2 => (0..32usize).prop_map(Op::SetActive),
        5 => arb::message().prop_map(Op::Message),
        1 => vec(0..32usize, 0..3).prop_map(Op::Maximize),
        1 => (0..32usize, 0.0..1.0f64, 0.0..1.0f64).prop_map(|(w, x, y)| Op::Drop(w, x, y)),
    ]
}

fn area() -> impl Strategy<Value = Rect> {
    prop_oneof![
        6 => (-4000.0..4000.0f64, -2000.0..2000.0f64, 640.0..4000.0f64, 480.0..2400.0f64)
            .prop_map(|(x, y, w, h)| Rect::new(x.round(), y.round(), w.round(), h.round())),
        1 => (0.0..40.0f64, 0.0..40.0f64).prop_map(|(w, h)| Rect::new(0.0, 0.0, w.round(), h.round())),
        // Narrow and low: columns of a tenth, rows and cells thinner than
        // a gap, held at the minimum (I-L10).
        1 => (40.0..640.0f64, 40.0..480.0f64).prop_map(|(w, h)| Rect::new(0.0, 0.0, w.round(), h.round())),
    ]
}

/// A layout of `kind` after `ops`, with the windows it holds and the ones
/// maximized.
pub fn build(
    kind: Kind,
    params: &LayoutParams,
    ops: &[Op],
    area: Rect,
) -> (Box<dyn Layout>, Vec<WindowId>, Vec<WindowId>) {
    let mut layout = layout::make(kind, params);
    let mut next = 1;
    let mut maximized = Vec::new();
    let mut scroll = 0.0;
    for op in ops {
        let windows = layout.windows();
        let pick = |i: usize| (!windows.is_empty()).then(|| windows[i % windows.len()]);
        match op {
            Op::Insert => {
                layout.insert(WindowId(next));
                next += 1;
            }
            Op::Remove(i) => {
                if let Some(w) = pick(*i) {
                    assert!(layout.remove(w));
                    maximized.retain(|&m| m != w);
                }
            }
            Op::SetActive(i) => {
                if let Some(w) = pick(*i) {
                    layout.set_active(w);
                    assert_eq!(layout.active(), Some(w));
                }
            }
            Op::Message(m) => {
                layout.message(*m);
            }
            Op::Maximize(list) => {
                maximized = list.iter().filter_map(|&i| pick(i)).collect();
            }
            Op::Drop(i, fx, fy) => {
                if let Some(w) = pick(*i) {
                    let point = PointF::new(area.x + fx * area.w, area.y + fy * area.h);
                    let hint = layout.hint(w, area, scroll, point).expect("a drop place");
                    layout.remove(w);
                    layout.insert_at(w, hint.insertion);
                    assert!(layout.contains(w));
                }
            }
        }
        layout.set_maximized(&maximized);
        scroll = layout.arrange(area, scroll).scroll;
    }
    let windows = layout.windows();
    (layout, windows, maximized)
}

const EPS: f64 = 1e-6;

fn overlap(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.w - EPS && b.x < a.x + a.w - EPS && a.y < b.y + b.h - EPS && b.y < a.y + a.h - EPS
}

/// A tile held at the minimum tile size (or near it): its cell was smaller,
/// and it may lie over its neighbours.
fn held(r: Rect) -> bool {
    r.w <= layout::MIN_TILE + EPS || r.h <= layout::MIN_TILE + EPS
}

fn inside(r: Rect, area: Rect) -> bool {
    r.x >= area.x - EPS
        && r.y >= area.y - EPS
        && r.x + r.w <= area.x + area.w + EPS
        && r.y + r.h <= area.y + area.h + EPS
}

/// I-L2: what an arrangement must be.
fn check_arrangement(
    kind: Kind,
    layout: &dyn Layout,
    a: &Arrangement,
    area: Rect,
    params: &LayoutParams,
    maximized: &[WindowId],
) -> Result<(), String> {
    let windows = layout.windows();
    let order: Vec<WindowId> = a.tiles.iter().map(|t| t.window).collect();
    if order != windows {
        return Err(format!("tiles {order:?} for windows {windows:?}"));
    }
    if !a.scroll.is_finite() {
        return Err(format!("scroll {}", a.scroll));
    }
    for t in &a.tiles {
        let r = t.rect;
        if ![r.x, r.y, r.w, r.h].iter().all(|v| v.is_finite()) || r.w < 0.0 || r.h < 0.0 {
            return Err(format!("{:?} gets {r:?}", t.window));
        }
    }
    // I-L10: no tile below the minimum each way, or all the area within
    // the outer gap where that is less (all the area where the outer gap
    // leaves nothing): never a tile of nothing.
    let span = |len: f64| {
        if len - 2.0 * params.outer_gap > 0.0 {
            len - 2.0 * params.outer_gap
        } else {
            len.max(0.0)
        }
    };
    let (min_w, min_h) = (layout::MIN_TILE.min(span(area.w)), layout::MIN_TILE.min(span(area.h)));
    for t in &a.tiles {
        let r = t.rect;
        if r.w < min_w - EPS || r.h < min_h - EPS {
            return Err(format!(
                "I-L10: {:?} at {r:?} is below the minimum {min_w} × {min_h}",
                t.window
            ));
        }
    }
    for w in a.hidden.iter().chain(&a.raised) {
        if !windows.contains(w) {
            return Err(format!("{w:?} hidden or raised but not in the layout"));
        }
    }
    if let Some(active) = layout.active()
        && a.hidden.contains(&active)
    {
        return Err(format!("the active window {active:?} is hidden"));
    }
    // The area inside the outer gap, which every tile stays in (columns:
    // across the strip's height only).
    let inner = area.inset(params.outer_gap);
    let roomy = inner.w > params.gap + 1.0 && inner.h > params.gap + 1.0;
    let columns = kind == Kind::Columns;
    // A tile held at the minimum stays inside it too.
    for t in &a.tiles {
        let r = t.rect;
        if !roomy {
            break;
        }
        let bounds = inner;
        let ok = if columns {
            r.y >= bounds.y - EPS && r.y + r.h <= bounds.y + bounds.h + EPS
        } else {
            inside(r, bounds)
        };
        if !ok {
            return Err(format!("{:?} at {r:?} leaves {inner:?}", t.window));
        }
    }
    // Columns show the active column whole when it fits.
    if columns
        && roomy
        && let Some(active) = layout.active()
        && let Some(t) = a.tiles.iter().find(|t| t.window == active)
        && t.rect.w > 0.0
        && t.rect.w <= inner.w + EPS
        && !(t.rect.x >= inner.x - EPS && t.rect.x + t.rect.w <= inner.x + inner.w + EPS)
    {
        return Err(format!(
            "active {active:?} at {:?} not shown whole in {inner:?}",
            t.rect
        ));
    }
    // I-G4: shown tiles never overlap (list layouts lay a maximized window
    // over the rest, raised; a tile held at the minimum may lie over its
    // neighbours).
    let shown: Vec<_> = a
        .tiles
        .iter()
        .filter(|t| !a.hidden.contains(&t.window))
        .filter(|t| columns || !maximized.contains(&t.window))
        .collect();
    for (i, x) in shown.iter().enumerate() {
        for y in &shown[i + 1..] {
            if overlap(x.rect, y.rect) && !held(x.rect) && !held(y.rect) {
                return Err(format!(
                    "{:?} {:?} overlaps {:?} {:?}",
                    x.window, x.rect, y.window, y.rect
                ));
            }
        }
    }
    // List layouts without maximized windows fill the inner area exactly.
    if !columns
        && kind != Kind::Monocle
        && maximized.is_empty()
        && !windows.is_empty()
        && roomy
        && !a.tiles.iter().any(|t| held(t.rect))
    {
        let half = params.gap / 2.0;
        let sum: f64 = a
            .tiles
            .iter()
            .map(|t| (t.rect.w + 2.0 * half) * (t.rect.h + 2.0 * half))
            .sum();
        let full = (inner.w + params.gap) * (inner.h + params.gap);
        if (sum - full).abs() > 1e-6 * full.max(1.0) {
            return Err(format!("the tiles cover {sum} of {full}"));
        }
    }
    Ok(())
}

fn params() -> impl Strategy<Value = LayoutParams> {
    arb::params()
}

proptest! {
    #![proptest_config(config(1024))]

    /// I-L2 for every layout after any operations.
    #[test]
    fn arrangements_are_sound(
        kind in arb::kind(),
        params in params(),
        ops in vec(op(), 0..40),
        area in area(),
        scroll in prop_oneof![Just(0.0), -5000.0..5000.0f64],
    ) {
        let (layout, _, maximized) = build(kind, &params, &ops, area);
        let a = layout.arrange(area, scroll);
        check_arrangement(kind, layout.as_ref(), &a, area, &params, &maximized).map_err(TestCaseError::fail)?;
        // Arranging again from its own scroll is stable (to rounding).
        let b = layout.arrange(area, a.scroll);
        prop_assert_eq!(&a.hidden, &b.hidden);
        prop_assert_eq!(&a.raised, &b.raised);
        prop_assert!((a.scroll - b.scroll).abs() < 1e-6, "scroll {} then {}", a.scroll, b.scroll);
        for (x, y) in a.tiles.iter().zip(&b.tiles) {
            let (p, q) = (x.rect.round(), y.rect.round());
            let near = |u: i32, v: i32| (u - v).abs() <= 1;
            prop_assert!(near(p.x, q.x) && near(p.y, q.y) && near(p.w, q.w) && near(p.h, q.h), "{:?} then {:?}", p, q);
        }
    }

    /// I-L4: removing the window just inserted gives the arrangement back,
    /// also when the view followed the new window meanwhile (as the model
    /// keeps the scroll offset an arrangement returns): the view goes back.
    #[test]
    fn removing_what_was_inserted_restores_the_arrangement(
        kind in arb::kind(),
        params in params(),
        ops in vec(op(), 0..40),
        area in area(),
        followed in any::<bool>(),
    ) {
        let (mut layout, _, maximized) = build(kind, &params, &ops, area);
        let scroll = layout.arrange(area, 0.0).scroll;
        let before = layout.arrange(area, scroll);
        let active = layout.active();
        layout.insert(WindowId(9999));
        layout.set_maximized(&maximized);
        let with_it = layout.arrange(area, scroll).scroll;
        prop_assert!(layout.remove(WindowId(9999)));
        layout.set_maximized(&maximized);
        prop_assert_eq!(layout.active(), active);
        let from = if followed { with_it } else { scroll };
        prop_assert_eq!(layout.arrange(area, from), before);
    }

    /// I-L5: everything scales: twice the area and twice the gaps give
    /// twice every rectangle.
    #[test]
    fn arrangements_scale(
        kind in arb::kind(),
        params in params(),
        ops in vec(op(), 0..30),
        // Focus and swaps by direction have thresholds of half a pixel,
        // which do not scale: areas of real outputs only.
        area in area().prop_filter("an output", |a| a.w >= 640.0 && a.h >= 480.0),
    ) {
        let mut double = params;
        double.gap *= 2.0;
        double.outer_gap *= 2.0;
        let big = Rect::new(area.x * 2.0, area.y * 2.0, area.w * 2.0, area.h * 2.0);
        // Directions have thresholds of half a pixel: no swaps or drops.
        // Neither what decides by whether a column is shown whole, within
        // half a pixel (`view::SLACK`): expanding a column, centring the
        // columns shown (regressions.rs,
        // `an_expanded_column_counts_a_column_half_a_pixel_off_the_view_as_shown`).
        let ops: Vec<Op> = ops
            .into_iter()
            .filter(|o| {
                !matches!(
                    o,
                    Op::Drop(..)
                        | Op::Message(
                            Message::Swap(_) | Message::MoveColumn(_) | Message::ExpandColumn | Message::CentreVisible
                        )
                )
            })
            .collect();
        let (small, ..) = build(kind, &params, &ops, area);
        let (large, ..) = build(kind, &double, &ops, big);
        let a = small.arrange(area, 0.0);
        let b = large.arrange(big, 0.0);
        prop_assert_eq!(a.tiles.len(), b.tiles.len());
        // The minimum tile is a number of pixels, which does not scale.
        if a.tiles.iter().chain(&b.tiles).any(|t| held(t.rect)) {
            return Ok(());
        }
        for (x, y) in a.tiles.iter().zip(&b.tiles) {
            let close = |p: f64, q: f64| (2.0 * p - q).abs() <= 1e-6 * q.abs().max(1.0);
            prop_assert!(
                close(x.rect.x, y.rect.x) && close(x.rect.y, y.rect.y) && close(x.rect.w, y.rect.w) && close(x.rect.h, y.rect.h),
                "{:?}: {:?} ×2 is not {:?}", x.window, x.rect, y.rect
            );
        }
        prop_assert!((2.0 * a.scroll - b.scroll).abs() <= 1e-6 * b.scroll.abs().max(1.0));
        prop_assert_eq!(a.hidden, b.hidden);
        prop_assert_eq!(a.raised, b.raised);
    }

    /// I-L6: a list layout's rectangles depend on how many windows there
    /// are, not on which they are or which is active.
    #[test]
    fn list_layouts_do_not_care_which_window_is_where(
        kind in arb::kind().prop_filter("list layouts", |k| *k != Kind::Columns),
        n in 1..20u64,
        active in 0..20u64,
        perm in Just(()).prop_perturb(|_, mut rng| rng.random::<u64>()),
    ) {
        let params = LayoutParams::default();
        let area = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let mut a = layout::make(kind, &params);
        let mut b = layout::make(kind, &params);
        let mut order: Vec<u64> = (1..=n).collect();
        // A permutation from the seed.
        let mut s = perm;
        for i in (1..order.len()).rev() {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            order.swap(i, (s >> 33) as usize % (i + 1));
        }
        for i in 1..=n {
            a.insert(WindowId(i));
        }
        for &i in &order {
            b.insert(WindowId(i));
        }
        b.set_active(WindowId(active % n + 1));
        let ra: Vec<_> = a.arrange(area, 0.0).tiles.iter().map(|t| t.rect.round()).collect();
        let rb: Vec<_> = b.arrange(area, 0.0).tiles.iter().map(|t| t.rect.round()).collect();
        prop_assert_eq!(ra, rb);
    }

    /// I-L7: the grid against a plain reference.
    #[test]
    fn the_grid_is_what_the_reference_says(n in 1..400usize, area in area()) {
        let rects = <grid::Grid as layout::Shape>::rects(&grid::Grid, n, 0, area);
        let reference = reference_grid(n, area);
        prop_assert_eq!(rects.len(), n);
        for (i, (r, e)) in rects.iter().zip(&reference).enumerate() {
            let close = |p: f64, q: f64| (p - q).abs() <= 1e-6 * q.abs().max(1.0);
            prop_assert!(close(r.x, e.x) && close(r.y, e.y) && close(r.w, e.w) && close(r.h, e.h), "{}: {:?} vs {:?}", i, r, e);
        }
    }

    /// I-L8: converting a layout keeps its windows, their order and the
    /// active one.
    #[test]
    fn converting_keeps_order_and_active(
        from in arb::kind(),
        to in arb::kind(),
        ops in vec(op(), 0..30),
    ) {
        let params = LayoutParams::default();
        let area = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let (layout, windows, _) = build(from, &params, &ops, area);
        let converted = layout::convert(layout.as_ref(), to, &params);
        // Columns order windows column by column; converting into columns
        // makes one column each, in that order.
        prop_assert_eq!(converted.windows(), windows);
        prop_assert_eq!(converted.active(), layout.active());
    }
}

/// The reference grid: c columns with c² ≥ n the least, rows ⌈n / c⌉; cell
/// i is in row i / c, column i % c; the last row's cells share its width.
fn reference_grid(n: usize, area: Rect) -> Vec<Rect> {
    let mut c = 1;
    while c * c < n {
        c += 1;
    }
    let rows = n.div_ceil(c);
    (0..n)
        .map(|i| {
            let (row, col) = (i / c, i % c);
            let in_row = if row + 1 == rows { n - row * c } else { c };
            let w = area.w / in_row as f64;
            let h = area.h / rows as f64;
            Rect::new(area.x + w * col as f64, area.y + h * row as f64, w, h)
        })
        .collect()
}
