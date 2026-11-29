//! Scripted layouts through the model: chosen by name like the built-in
//! ones, hidden and raised windows, tabs, the hooks and their defaults,
//! clamping to minimum sizes, the fallback, results kept until their input
//! changes, state kept across a reload.

use metator::geom::{IRect, PointF, Rect, Size};
use metator::layout::{self, Direction, Insertion, Kind, LayoutParams, Message};
use metator::model::{Command, Input, Model, Targets, WindowInfo};
use metator::script::Level;

use super::{SCREEN, attach, model, notices, scripts, w};

const ROW: &str = r#"
-- Every window side by side, the first `ratio` of the width when there are two.
metator.layout("row", {
    state = { ratio = 0.5 },
    arrange = function(ctx)
        local a, n, out = ctx.area, ctx.count, {}
        if n == 2 then
            local r = ctx.state.ratio
            return { { x = a.x, y = a.y, w = a.w * r, h = a.h }, { x = a.x + a.w * r, y = a.y, w = a.w * (1 - r), h = a.h } }
        end
        for i = 1, n do
            out[i] = { x = a.x + a.w / n * (i - 1), y = a.y, w = a.w / n, h = a.h }
        end
        return out
    end,
})

-- One at a time: every window the whole area, only the active one shown.
metator.layout("deck", {
    sequential = true,
    arrange = function(ctx)
        local out, hidden = {}, {}
        for i, win in ctx.windows do
            out[i] = ctx.area
            if not win.active then table.insert(hidden, win.id) end
        end
        return { rects = out, hidden = hidden }
    end,
})

-- The first two as tabs of one place, the rest beside them.
metator.layout("tabbed-pair", {
    arrange = function(ctx)
        local a, n = ctx.area, ctx.count
        if n < 2 then return { a } end
        local w = a.w / (n - 1)
        local out = { { x = a.x, y = a.y, w = w, h = a.h }, { x = a.x, y = a.y, w = w, h = a.h } }
        for i = 3, n do out[i] = { x = a.x + w * (i - 2), y = a.y, w = w, h = a.h } end
        local first, second = ctx.windows[1], ctx.windows[2]
        local hide = if second.active then first.id else second.id
        return { rects = out, hidden = { hide }, tabs = { { first.id, second.id } } }
    end,
})

-- Hooks: focus always goes to the first window, moving reverses the order,
-- new windows go first.
metator.layout("hooked", {
    arrange = function(ctx)
        local a, n, out = ctx.area, ctx.count, {}
        for i = 1, n do out[i] = { x = a.x, y = a.y + a.h / n * (i - 1), w = a.w, h = a.h / n } end
        return out
    end,
    focus = function(ctx, direction)
        return ctx.windows[1].id
    end,
    move = function(ctx, direction)
        local order = {}
        for i = ctx.count, 1, -1 do table.insert(order, ctx.windows[i].id) end
        return { order = order }
    end,
    insert = function(ctx, window, near)
        return 1
    end,
    drop = function(ctx, window, point)
        return ctx.count + 1
    end,
})

-- Asks for less than a window's minimum and more than the area.
metator.layout("careless", function(ctx)
    local out = {}
    for i = 1, ctx.count do out[i] = { x = -100, y = 0, w = 10, h = 99999 } end
    return out
end)
"#;

fn rect(t: &Targets, n: u64) -> IRect {
    t.windows[&w(n)].rect.expect("a target")
}

fn open(model: &mut Model, n: u64) {
    model.apply(Input::WindowOpened {
        id: w(n),
        info: WindowInfo {
            identifier: Some(format!("w{n}")),
            app_id: Some(format!("app{n}")),
            title: Some(format!("window {n}")),
            ..Default::default()
        },
    });
}

fn set(model: &mut Model, name: &str) {
    let kind = Kind::from_name(name).unwrap_or_else(|| panic!("{name} is a layout"));
    model.apply(Input::Command(Command::SetLayout(kind)));
}

#[test]
fn a_scripted_layout_is_chosen_by_name_like_a_built_in_one() {
    let s = scripts(&[("row", ROW)]);
    let mut m = model(&s);
    for n in 1..=3 {
        open(&mut m, n);
    }
    assert!(m.layout_names().contains(&"row"), "{:?}", m.layout_names());
    set(&mut m, "row");
    let t = m.targets();
    // Thirds of the area with gaps of 8 between and around, edges rounded.
    assert_eq!(rect(&t, 1), IRect::new(8, 8, 629, 1064));
    assert_eq!(rect(&t, 2), IRect::new(645, 8, 630, 1064));
    assert_eq!(rect(&t, 3), IRect::new(1283, 8, 629, 1064));
    assert_eq!(m.outputs()[0].workspaces[0].layout().name(), "row");

    // The cycle goes on from the built-in ones to the scripted ones.
    set(&mut m, "dwindle");
    m.apply(Input::Command(Command::CycleLayout(true)));
    assert_eq!(m.outputs()[0].workspaces[0].layout().name(), "row");
    // And the shell's state lists them.
    let state = metator::state_out::snapshot(&m);
    assert!(state.layouts.contains(&"deck"), "{:?}", state.layouts);
}

#[test]
fn a_scripted_layout_hides_and_raises_like_monocle() {
    let s = scripts(&[("row", ROW)]);
    let mut m = model(&s);
    for n in 1..=3 {
        open(&mut m, n);
    }
    set(&mut m, "deck");
    let t = m.targets();
    assert!(t.windows[&w(3)].visible && !t.windows[&w(1)].visible && !t.windows[&w(2)].visible);
    assert!((1..=3).all(|n| rect(&t, n) == IRect::new(8, 8, 1904, 1064)));
    // Sequential: left goes to the previous window, which is shown.
    m.apply(Input::Command(Command::Focus(Direction::Left)));
    let t = m.targets();
    assert_eq!(m.focus(), Some(w(2)));
    assert!(t.windows[&w(2)].visible && !t.windows[&w(3)].visible);
}

#[test]
fn a_scripted_layout_groups_windows_as_tabs() {
    let s = scripts(&[("row", ROW)]);
    let mut m = model(&s);
    for n in 1..=3 {
        open(&mut m, n);
    }
    set(&mut m, "tabbed-pair");
    m.apply(Input::Command(Command::FocusWindow(w(2))));
    let t = m.targets();
    let tabs = m.tabs(w(2)).expect("2 is a tab");
    assert_eq!(tabs.windows, [w(1), w(2)]);
    assert_eq!(tabs.windows[tabs.active], w(2));
    assert!(!t.windows[&w(1)].visible && t.windows[&w(2)].visible);
    assert_eq!(m.tabs(w(3)), None);
    // The group moves together.
    assert_eq!(m.outputs()[0].workspaces[0].layout().group(w(1)), [w(1), w(2)]);
}

#[test]
fn the_hooks_decide_focus_moves_inserts_and_drops() {
    let s = scripts(&[("row", ROW)]);
    let mut m = model(&s);
    open(&mut m, 1);
    set(&mut m, "hooked");
    let _ = m.targets();
    open(&mut m, 2);
    open(&mut m, 3);
    let layout = m.outputs()[0].workspaces[0].layout();
    assert_eq!(layout.windows(), [w(3), w(2), w(1)], "insert: new windows go first");
    m.apply(Input::Command(Command::FocusWindow(w(1))));
    m.apply(Input::Command(Command::Focus(Direction::Up)));
    assert_eq!(m.focus(), Some(w(3)), "focus: always the first");
    m.apply(Input::Command(Command::Layout(Message::Swap(Direction::Down))));
    assert_eq!(
        m.outputs()[0].workspaces[0].layout().windows(),
        [w(1), w(2), w(3)],
        "move: reversed"
    );
    let area = SCREEN.to_rect();
    let hint = m.outputs()[0].workspaces[0]
        .layout()
        .hint(w(9), area, 0.0, PointF::new(10.0, 10.0))
        .unwrap();
    assert_eq!(hint.insertion, Insertion::At(3), "drop: at the end");
}

#[test]
fn without_hooks_the_defaults_come_from_the_rectangles_and_the_state() {
    let s = scripts(&[("row", ROW)]);
    let mut m = model(&s);
    open(&mut m, 1);
    open(&mut m, 2);
    set(&mut m, "row");
    let t = m.targets();
    assert_eq!(rect(&t, 1).w, 948);
    // Focus by geometry.
    assert_eq!(m.focus(), Some(w(2)));
    m.apply(Input::Command(Command::Focus(Direction::Left)));
    assert_eq!(m.focus(), Some(w(1)));
    // grow-column grows state.ratio for the window on the left.
    m.apply(Input::Command(Command::Layout(Message::ResizeColumn(0.1))));
    let t = m.targets();
    assert_eq!(rect(&t, 1).w, 1139, "0.6 of the width");
    let info = m.outputs()[0].workspaces[0].layout().info();
    assert!((info.ratio.unwrap() - 0.6).abs() < 1e-9, "{info:?}");
    // A swap by geometry.
    m.apply(Input::Command(Command::Layout(Message::Swap(Direction::Right))));
    assert_eq!(m.outputs()[0].workspaces[0].layout().windows(), [w(2), w(1)]);
    // A drop where the tile under the pointer is.
    let hint = m.outputs()[0].workspaces[0]
        .layout()
        .hint(w(9), SCREEN.to_rect(), 0.0, PointF::new(1900.0, 500.0))
        .unwrap();
    assert_eq!(hint.insertion, Insertion::At(1));
}

#[test]
fn rectangles_are_clamped_to_the_area_and_the_windows_minimum() {
    let s = scripts(&[("row", ROW)]);
    let mut m = model(&s);
    m.apply(Input::WindowOpened {
        id: w(1),
        info: WindowInfo {
            min_size: Size::new(400, 300),
            ..Default::default()
        },
    });
    set(&mut m, "careless");
    let t = m.targets();
    assert_eq!(rect(&t, 1), IRect::new(0, 0, 400, 1080));
    let warnings = notices(&s, Level::Warning);
    let all: Vec<&str> = warnings.iter().map(|n| n.message.as_str()).collect();
    assert!(all.iter().any(|m| m.contains("minimum 400")), "{all:?}");
    // Said once, not at every update.
    m.apply(Input::Command(Command::FocusWindow(w(1))));
    let _ = m.targets();
    assert!(notices(&s, Level::Warning).is_empty());
}

#[test]
fn a_layout_whose_script_is_missing_or_broken_uses_its_fallback() {
    let s = scripts(&[(
        "broken",
        "metator.layout('broken', { fallback = 'master-stack', arrange = function(ctx) return 'not rectangles' end })",
    )]);
    let params = LayoutParams::default();
    let fallback = |kind: Kind| {
        let mut l = layout::make(kind, &params);
        for n in 1..=3 {
            l.insert(w(n));
        }
        l.arrange(Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0).tiles
    };
    let mut missing = layout::make(Kind::script("not-defined-anywhere"), &params);
    attach(missing.as_mut(), &s);
    let mut broken = layout::make(Kind::script("broken"), &params);
    attach(broken.as_mut(), &s);
    for n in 1..=3 {
        missing.insert(w(n));
        broken.insert(w(n));
    }
    let area = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    assert_eq!(missing.arrange(area, 0.0).tiles, fallback(Kind::Grid));
    assert_eq!(broken.arrange(area, 0.0).tiles, fallback(Kind::MasterStack));
    let errors = notices(&s, Level::Error);
    assert!(errors[0].message.contains("not a list of rectangles"), "{errors:?}");
}

#[test]
fn an_arrangement_is_kept_until_its_input_changes() {
    let s = scripts(&[("row", ROW)]);
    let mut m = model(&s);
    open(&mut m, 1);
    open(&mut m, 2);
    set(&mut m, "row");
    let _ = m.targets();
    let calls = |s: &metator::script::Scripts| s.list()[0]["calls"].as_u64().unwrap();
    let before = calls(&s);
    for _ in 0..10 {
        let _ = m.targets();
    }
    assert_eq!(calls(&s), before, "nothing changed, nothing called");
    // A new title is new input.
    m.apply(Input::WindowInfo {
        id: w(1),
        info: WindowInfo {
            title: Some("renamed".into()),
            ..Default::default()
        },
    });
    let _ = m.targets();
    assert_eq!(calls(&s), before + 1);
}

#[test]
fn a_layouts_state_survives_its_script_loading_again() {
    let s = scripts(&[("row", ROW)]);
    let mut m = model(&s);
    open(&mut m, 1);
    open(&mut m, 2);
    set(&mut m, "row");
    let _ = m.targets();
    m.apply(Input::Command(Command::FocusWindow(w(1))));
    m.apply(Input::Command(Command::Layout(Message::ResizeColumn(0.2))));
    assert_eq!(rect(&m.targets(), 1).w, 1330);
    s.reload();
    assert_eq!(rect(&m.targets(), 1).w, 1330, "the ratio is the workspace's");
    // And switching away and back keeps it too.
    set(&mut m, "grid");
    set(&mut m, "row");
    assert_eq!(rect(&m.targets(), 1).w, 1330);
}

#[test]
fn the_same_inputs_give_the_same_targets() {
    let run = || {
        let s = scripts(&[("row", ROW), ("grid", super::grid::GRID)]);
        let mut m = model(&s);
        let mut out = Vec::new();
        for n in 1..=6 {
            open(&mut m, n);
            for name in ["row", "deck", "tabbed-pair", "hooked", "script-grid"] {
                set(&mut m, name);
                out.push(m.targets());
                m.apply(Input::Command(Command::Focus(Direction::Left)));
                m.apply(Input::Command(Command::Layout(Message::Swap(Direction::Up))));
            }
        }
        out
    };
    assert_eq!(run(), run());
}
