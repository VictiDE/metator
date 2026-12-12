//! Hot corners (`metator::corners`): where they are declared, and when one
//! runs, with what limen would say of the pointer and the time given by
//! the test. Each rule of the module's docs has a test here.

use std::time::{Duration, Instant};

use metator::corners::{Blocks, Corners, Region, block, corner_rect, regions};
use metator::geom::IRect;
use metator::model::{Command, Input, Mode, OutputId, PointerAction, SeatId};
use proptest::prelude::*;
use victi_config::{Action, Corner, HotCorner, HotCornersConfig};

use super::{add, command, model};

const LEFT: IRect = IRect::new(0, 0, 1920, 1080);
const RIGHT: IRect = IRect::new(1920, 0, 1920, 1080);

/// The reference layout: HDMI-A-1 at 0,0 and DP-1 at 1920,0, the same
/// height.
fn owners() -> Vec<(String, IRect)> {
    vec![("HDMI-A-1".into(), LEFT), ("DP-1".into(), RIGHT)]
}

fn config(entries: Vec<HotCorner>) -> HotCornersConfig {
    HotCornersConfig {
        corners: entries,
        ..HotCornersConfig::default()
    }
}

fn corner(at: Corner, action: Action) -> HotCorner {
    HotCorner::new(at, action)
}

/// Corners as metator keeps them, declared on the reference layout, the
/// pointer in the middle of the left monitor then and moving since (limen
/// says where it is before each region it enters).
fn declared(entries: Vec<HotCorner>) -> Corners {
    let mut corners = Corners::new(config(entries));
    corners.set_available(true);
    corners.set_outputs(owners());
    assert!(corners.to_declare().is_some());
    corners.pointer_at(960.0, 540.0);
    corners.declared();
    corners.pointer_at(1.0, 1.0);
    corners
}

/// The region limen reports for a point: the first declared one holding
/// it (`limen::protocol::wm::region_at`).
fn region_at(corners: &Corners, x: f64, y: f64) -> u32 {
    corners
        .regions()
        .iter()
        .position(|r| {
            x >= f64::from(r.rect.x)
                && y >= f64::from(r.rect.y)
                && x < f64::from(r.rect.x + r.rect.w)
                && y < f64::from(r.rect.y + r.rect.h)
        })
        .map_or(0, |i| i as u32 + 1)
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn nothing() -> Blocks {
    Blocks::default()
}

fn find<'a>(regions: &'a [Region], output: &str, at: Corner) -> Option<&'a Region> {
    regions.iter().find(|r| r.output == output && r.corner == at)
}

// Where the corners are ------------------------------------------------------

/// Outer corners are squares of `size` in the corner; the corners where
/// the reference layout's two monitors meet (the left one's right corners, the right
/// one's left corners) are not declared unless the entry says `inner`.
#[test]
fn corners_two_monitors_share_are_left_out_unless_inner() {
    let all = |inner: bool| {
        [
            Corner::TopLeft,
            Corner::TopRight,
            Corner::BottomLeft,
            Corner::BottomRight,
        ]
        .into_iter()
        .map(|at| HotCorner {
            inner,
            ..corner(at, Action::ToggleOverview)
        })
        .collect::<Vec<_>>()
    };
    let outer = regions(&config(all(false)), &owners());
    let rects: Vec<(&str, Corner, IRect)> = outer.iter().map(|r| (r.output.as_str(), r.corner, r.rect)).collect();
    assert_eq!(
        rects,
        [
            ("HDMI-A-1", Corner::TopLeft, IRect::new(0, 0, 3, 3)),
            ("HDMI-A-1", Corner::BottomLeft, IRect::new(0, 1077, 3, 3)),
            ("DP-1", Corner::TopRight, IRect::new(3837, 0, 3, 3)),
            ("DP-1", Corner::BottomRight, IRect::new(3837, 1077, 3, 3)),
        ]
    );
    assert!(outer.iter().all(|r| !r.inner));

    // With inner: the shared corners too, each a column one pixel wide at
    // the shared edge, as tall as the size.
    let both = regions(&config(all(true)), &owners());
    assert_eq!(both.len(), 8);
    let tr = find(&both, "HDMI-A-1", Corner::TopRight).unwrap();
    assert_eq!((tr.rect, tr.inner), (IRect::new(1919, 0, 1, 3), true));
    let tl = find(&both, "DP-1", Corner::TopLeft).unwrap();
    assert_eq!((tl.rect, tl.inner), (IRect::new(1920, 0, 1, 3), true));
    let br = find(&both, "HDMI-A-1", Corner::BottomRight).unwrap();
    assert_eq!(br.rect, IRect::new(1919, 1077, 1, 3));
    // The outer ones are the same squares.
    assert_eq!(
        find(&both, "HDMI-A-1", Corner::TopLeft).unwrap().rect,
        IRect::new(0, 0, 3, 3)
    );
}

/// A monitor above another (sharing a horizontal edge), and one touching
/// only at a corner: the shared side is cut to a row, a corner that only
/// touches diagonally to the corner pixel.
#[test]
fn shared_rows_and_diagonal_corners() {
    let top = IRect::new(0, 0, 1000, 500);
    let below = IRect::new(0, 500, 1000, 500);
    let diagonal = IRect::new(1000, 1000, 400, 400);
    let (rect, inner) = corner_rect(&top, Corner::BottomLeft, 4, &[&below]).unwrap();
    assert_eq!((rect, inner), (IRect::new(0, 499, 4, 1), true));
    let (rect, inner) = corner_rect(&below, Corner::TopRight, 4, &[&top]).unwrap();
    assert_eq!((rect, inner), (IRect::new(996, 500, 4, 1), true));
    // `below`'s bottom-right corner pixel (999, 999) touches `diagonal`'s
    // top-left (1000, 1000) only diagonally.
    let (rect, inner) = corner_rect(&below, Corner::BottomRight, 4, &[&diagonal]).unwrap();
    assert_eq!((rect, inner), (IRect::new(999, 999, 1, 1), true));
    // Nothing beside: the square.
    let (rect, inner) = corner_rect(&top, Corner::TopLeft, 4, &[&below]).unwrap();
    assert_eq!((rect, inner), (IRect::new(0, 0, 4, 4), false));
    // A size larger than the output: the output.
    let tiny = IRect::new(0, 0, 2, 3);
    assert_eq!(
        corner_rect(&tiny, Corner::TopLeft, 64, &[]).unwrap().0,
        IRect::new(0, 0, 2, 3)
    );
}

/// An entry for one output takes that output's corner before an entry for
/// every output; other outputs keep the general one.
#[test]
fn an_outputs_own_entry_comes_first() {
    let mut own = corner(Corner::TopLeft, Action::ToggleMode);
    own.on_output = Some("DP-1".into());
    let mut dp_right = corner(Corner::TopRight, Action::ToggleOverview);
    dp_right.on_output = Some("DP-1".into());
    let entries = vec![corner(Corner::TopLeft, Action::ToggleOverview), own, dp_right];
    let mut stacked = owners();
    stacked[1].1 = IRect::new(0, 1080, 1920, 1080);
    let got = regions(&config(entries), &stacked);
    assert_eq!(find(&got, "HDMI-A-1", Corner::TopLeft).unwrap().entry, 0);
    assert_eq!(
        find(&got, "DP-1", Corner::TopLeft).map(|r| r.entry),
        None,
        "inner: below HDMI-A-1"
    );
    assert_eq!(find(&got, "DP-1", Corner::TopRight).map(|r| r.entry), None, "inner too");
    assert!(find(&got, "HDMI-A-1", Corner::TopRight).is_none(), "DP-1's entry only");
    // Side by side, DP-1's own top-right is outer.
    let entries = vec![corner(Corner::TopLeft, Action::ToggleOverview), dp_right_entry()];
    let got = regions(&config(entries), &owners());
    assert_eq!(find(&got, "DP-1", Corner::TopRight).unwrap().entry, 1);
    assert!(find(&got, "HDMI-A-1", Corner::TopRight).is_none());
}

fn dp_right_entry() -> HotCorner {
    let mut entry = corner(Corner::TopRight, Action::ToggleOverview);
    entry.on_output = Some("DP-1".into());
    entry
}

/// Nothing is declared before the compositor says it can, nor while no
/// corner was ever wanted; turning them all off declares none (once).
#[test]
fn what_is_declared_and_when() {
    let mut corners = Corners::new(config(vec![corner(Corner::TopLeft, Action::ToggleOverview)]));
    corners.set_outputs(owners());
    assert_eq!(corners.to_declare(), None, "not available");
    corners.set_available(true);
    assert_eq!(corners.to_declare(), Some(vec![IRect::new(0, 0, 3, 3)]));
    corners.declared();
    assert_eq!(corners.to_declare(), None, "declared already");
    // The same outputs again: nothing.
    corners.set_outputs(owners());
    assert_eq!(corners.to_declare(), None);
    // Off: none, declared once.
    let mut off = corners.config().clone();
    off.enabled = false;
    corners.set_config(off);
    assert_eq!(corners.to_declare(), Some(vec![]));
    corners.declared();
    assert_eq!(corners.to_declare(), None);
    // No corner configured from the start: nothing ever declared.
    let mut none = Corners::new(HotCornersConfig::default());
    none.set_available(true);
    none.set_outputs(owners());
    assert_eq!(none.to_declare(), None);
    assert_eq!(
        Corners::wire(&[IRect::new(1, 2, 3, 4)]),
        [1i32, 2, 3, 4]
            .iter()
            .flat_map(|v| v.to_ne_bytes())
            .collect::<Vec<u8>>()
    );
}

// When a corner runs --------------------------------------------------------

/// Once per entry: after its delay, once, never again while the pointer
/// rests there.
#[test]
fn a_corner_runs_once_per_entry() {
    let mut c = declared(vec![corner(Corner::TopLeft, Action::ToggleOverview)]);
    let t = Instant::now();
    assert_eq!(c.due(), None, "nowhere yet");
    c.report(region_at(&c, 0.0, 0.0), 0, t);
    assert_eq!(c.due(), Some(t + ms(200)));
    assert!(c.poll(t + ms(199), &nothing()).is_none(), "not before the delay");
    let fired = c.poll(t + ms(200), &nothing()).expect("runs at its delay");
    assert_eq!(fired.action, Action::ToggleOverview);
    assert_eq!((fired.output.as_str(), fired.corner), ("HDMI-A-1", Corner::TopLeft));
    assert_eq!(c.due(), None);
    // Resting, moving inside it (limen says nothing then), time passing.
    for later in [300, 1000, 60_000] {
        assert!(c.poll(t + ms(later), &nothing()).is_none());
    }
    // The same region said again (a reload declared it anew): still spent.
    c.report(1, 0, t + ms(70_000));
    assert!(c.poll(t + ms(80_000), &nothing()).is_none());
    assert_eq!(c.fired(), 1);
}

/// A corner the pointer is in when the corners are first declared, without
/// having moved (limen starts it at the top-left corner), or found with no
/// place said at all (metator started again while it rests there), was not
/// entered: nothing runs until it leaves and comes back.
#[test]
fn a_corner_the_pointer_did_not_come_to_runs_nothing() {
    let entries = vec![corner(Corner::TopLeft, Action::ToggleOverview)];
    let start = |at: Option<(f64, f64)>| {
        let mut c = Corners::new(config(entries.clone()));
        c.set_available(true);
        c.set_outputs(owners());
        if let Some((x, y)) = at {
            c.pointer_at(x, y);
        }
        c.declared();
        c
    };
    for at in [Some((0.0, 0.0)), None] {
        let mut c = start(at);
        let t = Instant::now();
        c.report(1, 0, t);
        assert!(c.poll(t + ms(1000), &nothing()).is_none(), "there already ({at:?})");
        c.pointer_at(400.0, 300.0);
        c.report(0, 0, t + ms(1100));
        c.pointer_at(1.0, 1.0);
        c.report(1, 0, t + ms(1200));
        assert!(c.poll(t + ms(1400), &nothing()).is_some(), "brought there ({at:?})");
    }
    // No place known when declared: the first one said is where it starts.
    let mut c = start(None);
    c.pointer_at(0.5, 0.5);
    let t = Instant::now();
    c.report(1, 0, t);
    assert!(c.poll(t + ms(1000), &nothing()).is_none(), "its first place");
    // Brought there from elsewhere after the corners were declared: it runs.
    let mut c = start(Some((960.0, 540.0)));
    c.pointer_at(1.0, 1.0);
    c.report(1, 0, t);
    assert!(c.poll(t + ms(1000), &nothing()).is_some(), "brought there");
}

/// Leave and come back: it runs again; leave before the delay: nothing.
#[test]
fn leaving_and_coming_back_runs_it_again() {
    let mut c = declared(vec![corner(Corner::TopLeft, Action::ToggleOverview)]);
    let t = Instant::now();
    c.report(1, 0, t);
    assert!(c.poll(t + ms(250), &nothing()).is_some());
    c.report(0, 0, t + ms(300));
    assert_eq!(c.due(), None);
    c.report(1, 0, t + ms(400));
    assert!(c.poll(t + ms(500), &nothing()).is_none());
    assert!(c.poll(t + ms(600), &nothing()).is_some());
    // In and out within the delay: nothing, also later.
    c.report(0, 0, t + ms(700));
    c.report(1, 0, t + ms(800));
    c.report(0, 0, t + ms(900));
    assert!(c.poll(t + ms(2000), &nothing()).is_none());
    assert_eq!(c.fired(), 2);
}

/// Each thing limen says holds the pointer, during the dwell, spends the
/// entry: it never runs while it holds, nor once it lets go in the corner
/// (a drag let go there, the lock left with the pointer there).
#[test]
fn whatever_holds_the_pointer_spends_the_entry() {
    for held in [block::BUTTONS, block::GRAB, block::CONSTRAINT, block::LOCKED] {
        let mut c = declared(vec![corner(Corner::TopLeft, Action::ToggleOverview)]);
        let t = Instant::now();
        // Held as it comes in (a button held while moving into it).
        c.report(1, held, t);
        assert_eq!(c.due(), None, "{held}");
        assert!(c.poll(t + ms(500), &nothing()).is_none());
        c.report(1, 0, t + ms(600));
        assert!(
            c.poll(t + ms(2000), &nothing()).is_none(),
            "{held}: let go in the corner"
        );
        // Held during the dwell.
        c.report(0, 0, t + ms(2100));
        c.report(1, 0, t + ms(2200));
        c.report(1, held, t + ms(2300));
        c.report(1, 0, t + ms(2350));
        assert!(c.poll(t + ms(3000), &nothing()).is_none(), "{held}: during the dwell");
        // A clean entry runs.
        c.report(0, 0, t + ms(3100));
        c.report(1, 0, t + ms(3200));
        assert!(c.poll(t + ms(3400), &nothing()).is_some(), "{held}: a clean entry");
    }
}

/// What metator knows keeps it too, and spends the entry: the lock, a
/// window moved or resized, the switcher or the window menu open.
#[test]
fn the_lock_a_grab_and_metators_overlays_keep_it() {
    let keeps = [
        Blocks {
            locked: true,
            ..nothing()
        },
        Blocks {
            grab: true,
            ..nothing()
        },
        Blocks {
            overlay: true,
            ..nothing()
        },
    ];
    for blocks in keeps {
        let mut c = declared(vec![corner(Corner::TopLeft, Action::ToggleOverview)]);
        let t = Instant::now();
        c.report(1, 0, t);
        assert!(c.poll(t + ms(200), &blocks).is_none(), "{blocks:?}");
        assert!(c.poll(t + ms(400), &nothing()).is_none(), "{blocks:?}: spent");
        assert!(c.trigger("HDMI-A-1", Corner::TopLeft, &blocks).is_err());
    }
}

/// A fullscreen window covering the corner's output keeps it, unless the
/// entry says `in_fullscreen`; a fullscreen window on the other output
/// does not. Checked against the model: what `Blocks::of` reads.
#[test]
fn a_fullscreen_window_keeps_the_corners_of_its_output() {
    let mut m = model(Mode::Scrolling);
    m.apply(Input::OutputAdded {
        id: OutputId(2),
        key: "HDMI-A-1".into(),
        area: IRect::new(-1920, 0, 1920, 1080),
    });
    add(&mut m, 1);
    m.targets();
    assert_eq!(Blocks::of(&m, false, false), nothing());
    command(&mut m, Command::ToggleFullscreen);
    m.targets();
    let blocks = Blocks::of(&m, false, false);
    assert_eq!(blocks.fullscreen, ["DP-1"]);

    let mut games = corner(Corner::TopLeft, Action::ToggleMode);
    games.in_fullscreen = true;
    games.on_output = Some("HDMI-A-1".into());
    let mut c = Corners::new(config(vec![corner(Corner::TopRight, Action::ToggleOverview), games]));
    c.set_available(true);
    c.set_outputs(vec![
        ("HDMI-A-1".into(), IRect::new(-1920, 0, 1920, 1080)),
        ("DP-1".into(), crate::SCREEN),
    ]);
    c.declared();
    let dp_top_right = 1 + c
        .regions()
        .iter()
        .position(|r| r.output == "DP-1" && r.corner == Corner::TopRight)
        .unwrap() as u32;
    let t = Instant::now();
    c.report(dp_top_right, 0, t);
    assert!(c.poll(t + ms(300), &blocks).is_none(), "the game's output");
    // The other output's corner, which only that entry has, and one that
    // runs over fullscreen windows anyway.
    let mut blocks_left = blocks.clone();
    blocks_left.fullscreen.push("HDMI-A-1".into());
    let left_top_left = 1 + c
        .regions()
        .iter()
        .position(|r| r.output == "HDMI-A-1" && r.corner == Corner::TopLeft)
        .unwrap() as u32;
    c.report(left_top_left, 0, t + ms(400));
    assert!(c.poll(t + ms(700), &blocks_left).is_some(), "in_fullscreen");
    // Out of fullscreen: DP-1's corner runs.
    command(&mut m, Command::ToggleFullscreen);
    m.targets();
    c.report(0, 0, t + ms(800));
    c.report(dp_top_right, 0, t + ms(900));
    assert!(c.poll(t + ms(1200), &Blocks::of(&m, false, false)).is_some());
}

/// A window moved with the pointer is the model's grab: `Blocks::of` says
/// so.
#[test]
fn a_move_with_the_pointer_is_a_grab() {
    let mut m = model(Mode::Stacking);
    add(&mut m, 1);
    m.targets();
    let seat = SeatId(1);
    m.apply(Input::PointerMoved {
        seat,
        at: metator::geom::PointF::new(960.0, 540.0),
    });
    m.apply(Input::PointerBinding {
        seat,
        action: PointerAction::Move,
    });
    assert!(Blocks::of(&m, false, false).grab);
}

/// The pointer crossing from one monitor to the other along the top edge,
/// at an ordinary speed (a pixel per millisecond and much slower), passes
/// the inner corner of `inner = true` without running it; stopped on its
/// pixel column it runs. Without `inner` there is nothing to pass.
#[test]
fn crossing_between_the_monitors_runs_nothing() {
    for inner in [false, true] {
        let entries: Vec<HotCorner> = [Corner::TopRight, Corner::TopLeft]
            .into_iter()
            .map(|at| HotCorner {
                inner,
                ..corner(at, Action::ToggleOverview)
            })
            .collect();
        let mut c = declared(entries);
        let t = Instant::now();
        // From 1800 to 2040 along y = 1, at 1 px/ms down to 0.1 px/ms (a
        // pixel every 10 ms, 2.4 s for the way), an event every 8 ms as a
        // mouse sends them.
        for speed in [1.0, 0.5, 0.25, 0.1] {
            let mut last = u32::MAX;
            let mut now = t;
            let mut x = 1800.0;
            while x < 2040.0 {
                let region = region_at(&c, x, 1.0);
                if region != last {
                    c.report(region, 0, now);
                    last = region;
                }
                // metator wakes when it is due and polls.
                if let Some(due) = c.due()
                    && due <= now
                {
                    panic!("ran while crossing at {speed} px/ms, x = {x} (inner {inner})");
                }
                assert!(c.poll(now, &nothing()).is_none());
                now += ms(8);
                x += speed * 8.0;
            }
        }
        assert_eq!(c.fired(), 0);
        // Stopped on the last column of the left monitor.
        let region = region_at(&c, 1919.5, 1.0);
        assert_eq!(region != 0, inner);
        c.report(region, 0, t + ms(100_000));
        assert_eq!(c.poll(t + ms(100_300), &nothing()).is_some(), inner);
    }
}

/// A reload while the pointer rests in a corner that ran keeps it spent;
/// one that removes the corner, or turns corners off, runs nothing.
#[test]
fn reloads_while_resting() {
    let entries = vec![corner(Corner::TopLeft, Action::ToggleOverview)];
    let mut c = declared(entries.clone());
    let t = Instant::now();
    c.report(1, 0, t);
    assert!(c.poll(t + ms(200), &nothing()).is_some());
    let mut slower = config(entries);
    slower.delay = 400;
    c.set_config(slower);
    assert_eq!(c.to_declare(), None, "the same squares");
    c.report(1, 0, t + ms(300));
    assert!(c.poll(t + ms(5000), &nothing()).is_none());

    // Off while resting: nothing.
    let mut c = declared(vec![corner(Corner::TopLeft, Action::ToggleOverview)]);
    c.report(1, 0, t);
    let mut off = c.config().clone();
    off.enabled = false;
    c.set_config(off);
    assert!(c.poll(t + ms(500), &nothing()).is_none());
    // Removed while resting: nothing.
    let mut c = declared(vec![corner(Corner::TopLeft, Action::ToggleOverview)]);
    c.report(1, 0, t);
    c.set_config(config(vec![corner(Corner::BottomRight, Action::ToggleOverview)]));
    assert!(c.poll(t + ms(500), &nothing()).is_none());
    // A region number from before a declaration that is past the list: none.
    c.report(9, 0, t);
    assert_eq!(c.due(), None);
}

/// The socket's trigger runs a configured corner at once, and says why
/// not otherwise.
#[test]
fn the_socket_triggers_a_corner() {
    let mut c = declared(vec![corner(Corner::BottomLeft, Action::ToggleMode)]);
    let fired = c.trigger("HDMI-A-1", Corner::BottomLeft, &nothing()).unwrap();
    assert_eq!(fired.action, Action::ToggleMode);
    assert_eq!(c.fired(), 1);
    assert!(c.trigger("HDMI-A-1", Corner::TopLeft, &nothing()).is_err());
    assert!(
        c.trigger("DP-1", Corner::BottomLeft, &nothing()).is_err(),
        "inner, not declared"
    );
    let state = c.state();
    assert_eq!(state.fired, 1);
    assert_eq!(state.last.unwrap().action, "toggle-mode");
    assert_eq!(state.regions.len(), 1);
    assert_eq!(state.regions[0].rect, [0, 1077, 3, 3]);
}

// The rule for every layout --------------------------------------------------

/// Outputs side by side in a row, each at a random height offset (sharing
/// part of an edge, all of it, or only a corner), and random corners.
fn layouts() -> impl Strategy<Value = (Vec<(String, IRect)>, HotCornersConfig)> {
    let output = (200i32..2500, 200i32..1500, -1600i32..1600);
    let entry = (0usize..4, any::<bool>(), proptest::option::of(0usize..4));
    (
        proptest::collection::vec(output, 1..5),
        proptest::collection::vec(entry, 1..6),
        1u32..=64,
    )
        .prop_map(|(sizes, entries, size)| {
            let mut x = 0;
            let outputs: Vec<(String, IRect)> = sizes
                .iter()
                .enumerate()
                .map(|(i, &(w, h, y))| {
                    let rect = IRect::new(x, y.clamp(-h, h), w, h);
                    x += w;
                    (format!("OUT-{i}"), rect)
                })
                .collect();
            let all = [
                Corner::TopLeft,
                Corner::TopRight,
                Corner::BottomLeft,
                Corner::BottomRight,
            ];
            let mut corners = Vec::new();
            for (at, inner, on) in entries {
                let entry = HotCorner {
                    inner,
                    on_output: on.filter(|&o| o < outputs.len()).map(|o| outputs[o].0.clone()),
                    ..HotCorner::new(all[at], Action::ToggleOverview)
                };
                if !corners
                    .iter()
                    .any(|c: &HotCorner| c.corner == entry.corner && c.on_output == entry.on_output)
                {
                    corners.push(entry);
                }
            }
            let config = HotCornersConfig {
                size,
                corners,
                ..HotCornersConfig::default()
            };
            (outputs, config)
        })
}

fn holds(rect: &IRect, x: i32, y: i32) -> bool {
    x >= rect.x && y >= rect.y && x < rect.x + rect.w && y < rect.y + rect.h
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Every declared corner lies in its output, holds the output's corner
    /// pixel, overlaps no other; it is inner exactly when another output
    /// holds a pixel next to it outside its output (so a pointer can leave
    /// through it), and only an entry with `inner` declares an inner one,
    /// a pixel thick on each shared side.
    #[test]
    fn corners_lie_in_their_output_and_inner_ones_only_when_asked((outputs, config) in layouts()) {
        let declared = regions(&config, &outputs);
        for (i, r) in declared.iter().enumerate() {
            let (_, geometry) = outputs.iter().find(|(n, _)| *n == r.output).unwrap();
            let g = *geometry;
            prop_assert!(r.rect.w >= 1 && r.rect.h >= 1);
            prop_assert!(r.rect.x >= g.x && r.rect.y >= g.y);
            prop_assert!(r.rect.x + r.rect.w <= g.x + g.w && r.rect.y + r.rect.h <= g.y + g.h);
            let (cx, cy) = match r.corner {
                Corner::TopLeft => (g.x, g.y),
                Corner::TopRight => (g.x + g.w - 1, g.y),
                Corner::BottomLeft => (g.x, g.y + g.h - 1),
                Corner::BottomRight => (g.x + g.w - 1, g.y + g.h - 1),
            };
            prop_assert!(holds(&r.rect, cx, cy), "{r:?} misses its corner pixel");
            for other in &declared[i + 1..] {
                let apart = r.rect.x + r.rect.w <= other.rect.x
                    || other.rect.x + other.rect.w <= r.rect.x
                    || r.rect.y + r.rect.h <= other.rect.y
                    || other.rect.y + other.rect.h <= r.rect.y;
                prop_assert!(apart, "{r:?} overlaps {other:?}");
            }
            let entry = &config.corners[r.entry];
            prop_assert!(!r.inner || entry.inner);
            prop_assert!(entry.on_output.is_none() || entry.on_output.as_deref() == Some(r.output.as_str()));
            // Every pixel just outside the square, next to it: on another
            // output only for an inner corner, which is a pixel thick on
            // that side.
            let others: Vec<&IRect> = outputs.iter().filter(|(n, _)| *n != r.output).map(|(_, g)| g).collect();
            let beyond = |x: i32, y: i32| others.iter().any(|o| holds(o, x, y));
            let dx = if matches!(r.corner, Corner::TopLeft | Corner::BottomLeft) { -1 } else { 1 };
            let dy = if matches!(r.corner, Corner::TopLeft | Corner::TopRight) { -1 } else { 1 };
            let side = (r.rect.y..r.rect.y + r.rect.h).any(|y| beyond(cx + dx, y));
            let row = (r.rect.x..r.rect.x + r.rect.w).any(|x| beyond(x, cy + dy));
            if !r.inner {
                prop_assert!(!side && !row && !beyond(cx + dx, cy + dy), "{r:?} is not outer");
            }
            if side {
                prop_assert_eq!(r.rect.w, 1);
            }
            if row {
                prop_assert_eq!(r.rect.h, 1);
            }
        }
        // Every corner of every output with an entry for it is declared,
        // unless it is inner and the entry does not take inner ones.
        let all = [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight];
        for (name, g) in &outputs {
            let others: Vec<&IRect> = outputs.iter().filter(|(n, _)| n != name).map(|(_, g)| g).collect();
            for at in all {
                let entry = config
                    .corners
                    .iter()
                    .find(|c| c.corner == at && c.on_output.as_deref() == Some(name.as_str()))
                    .or_else(|| config.corners.iter().find(|c| c.corner == at && c.on_output.is_none()));
                let Some(entry) = entry else { continue };
                let (_, inner) = corner_rect(g, at, config.size, &others).unwrap();
                let found = declared.iter().any(|r| &r.output == name && r.corner == at);
                prop_assert_eq!(found, !inner || entry.inner, "{} {:?}", name, at);
            }
        }
    }
}
