//! The dock's window actions (`focus-window ID`, `minimize-window ID`)
//! under the strip's view rules: a window the dock brings back from
//! minimized opens a column like a new window, so minimizing it again at
//! once gives the view back as closing a quick window does; a window the
//! dock focuses on a column scrolled off is shown whole, and the view rests
//! where arranging again keeps it, whatever the centring.
//!
//! The geometry is the strip tests': columns 956 wide on the strip.

use metator::layout::{Centre, LayoutParams};
use metator::model::{Command, Input, Mode, Model, OutputId, Request};

use super::{SCREEN, add, command, model, rect, w};

fn cmd(model: &mut Model, c: Command) {
    command(model, c);
    model.targets();
}

fn minimize(model: &mut Model, n: u64) {
    model.apply(Input::Request {
        id: w(n),
        request: Request::Minimize,
    });
    model.targets();
}

fn scroll(model: &Model) -> f64 {
    let o = &model.outputs()[0];
    o.workspaces[o.active].scroll
}

fn in_layout(model: &Model, n: u64) -> bool {
    let ws = model.window(w(n)).unwrap().workspace;
    model.workspace(ws).unwrap().layout().windows().contains(&w(n))
}

/// Windows 1 to `n` in their own columns, each arranged as it opens.
fn strip(params: LayoutParams, n: u64) -> Model {
    let mut m = Model::new(Mode::Tiling, params);
    m.apply(Input::OutputAdded {
        id: OutputId(1),
        key: "DP-1".into(),
        area: SCREEN,
    });
    for i in 1..=n {
        add(&mut m, i);
        m.targets();
    }
    m
}

#[test]
fn a_window_the_dock_brings_back_and_minimizes_again_gives_the_view_back() {
    let mut m = strip(LayoutParams::default(), 4);
    // 4 to the dock; the view on 1 and 2, 2 focused.
    minimize(&mut m, 4);
    cmd(&mut m, Command::FocusWindow(w(1)));
    cmd(&mut m, Command::FocusWindow(w(2)));
    assert_eq!((scroll(&m), m.focus()), (0.0, Some(w(2))));
    // Brought back: a new column next to 2, the view follows it.
    cmd(&mut m, Command::FocusWindow(w(4)));
    assert!(in_layout(&m, 4));
    assert_eq!((scroll(&m), m.focus()), (956.0, Some(w(4))));
    // Minimized again at once: back to 2, the view where it was.
    minimize(&mut m, 4);
    assert!(!in_layout(&m, 4));
    assert_eq!((scroll(&m), m.focus()), (0.0, Some(w(2))));
    assert_eq!(rect(&m.targets(), 1).x, 8);
}

#[test]
fn focus_window_on_a_column_scrolled_off_rests_where_arranging_again_keeps_it() {
    for centre in [Centre::Never, Centre::Always, Centre::OnOverflow] {
        for single in [false, true] {
            for width in [0.5, 0.6, 1.0 / 3.0] {
                let params = LayoutParams {
                    centre,
                    centre_single: single,
                    default_width: width,
                    ..LayoutParams::default()
                };
                let mut m = strip(params, 6);
                for n in [1, 6, 3, 5, 2, 4, 1] {
                    cmd(&mut m, Command::FocusWindow(w(n)));
                    let s = scroll(&m);
                    let t = m.targets();
                    assert_eq!(scroll(&m), s, "{centre:?} {single} {width} {n}");
                    assert_eq!(m.targets(), t, "{centre:?} {single} {width} {n}: settled");
                    let r = rect(&t, n);
                    assert!(
                        r.x >= 0 && r.x + r.w <= 1920,
                        "{centre:?} {single} {width}: {n} shown whole: {r:?}"
                    );
                    assert_eq!(m.focus(), Some(w(n)));
                }
                // The dock's minimize and back on the focused column, in
                // every centring: it comes back shown whole.
                minimize(&mut m, 1);
                cmd(&mut m, Command::FocusWindow(w(1)));
                let r = rect(&m.targets(), 1);
                assert!(r.x >= 0 && r.x + r.w <= 1920, "{centre:?} {single} {width}: {r:?}");
            }
        }
    }
}
