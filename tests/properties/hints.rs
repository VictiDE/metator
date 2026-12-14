//! I-G13: a tiled window of scrolling columns is proposed a size within its
//! size hints (as metator takes them: `WindowInfo::hints_within` its
//! output's usable area, I-G9), unless the output cannot hold its minimum:
//! wider than the usable area less the outer gaps, or, in a column of
//! stacked windows, taller than what the column has once every window of it
//! has its minimum. A tiled window of any layout is never proposed more
//! than its maximum. Checked after every update of every sequence
//! (`invariants::check`), and here over sequences of hinted windows in
//! columns whose hints change while they are open.

use metator::geom::{IRect, Size};
use metator::layout::{Horizontal, Kind, Layout, Message};
use metator::model::{Command, Mode, Model, Targets, WindowId};
use proptest::collection::vec;
use proptest::option;
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

use super::arb::{self, InfoSpec, OpenSpec, Step};
use super::config;
use super::model::run;

/// I-G13 on one update.
pub fn check(model: &Model, targets: &Targets, out: &mut Vec<String>) {
    if !model.mode().tiled() {
        return;
    }
    let params = model.params();
    for (id, target) in &targets.windows {
        let Some(window) = model.window(*id) else {
            continue;
        };
        let (Some(r), Some(output)) = (target.rect, model.output_of(window.workspace)) else {
            continue;
        };
        let Some(ws) = model.workspace(window.workspace) else {
            continue;
        };
        if !target.tiled || window.minimized {
            continue;
        }
        let area = output.area;
        let (min, max) = window.info.hints_within(Some(area));
        // Never more than the maximum, in any layout.
        if (max.w > 0 && r.w > max.w) || (max.h > 0 && r.h > max.h) {
            out.push(format!(
                "I-G13: {id:?} is proposed {}×{}, more than its maximum {}×{}",
                r.w, r.h, max.w, max.h
            ));
        }
        // On outputs of a few pixels tiles collapse (I-G3, I-G9); list
        // layouts keep their cells.
        let roomy = f64::from(area.w) > 2.0 * params.outer_gap + params.gap + 64.0
            && f64::from(area.h) > 2.0 * params.outer_gap + params.gap + 64.0;
        if !roomy || ws.layout().name() != Kind::Columns.name() {
            continue;
        }
        // The widest and tallest a tile can be: the usable area less the
        // outer gaps.
        let room_w = (f64::from(area.w) - 2.0 * params.outer_gap).floor() as i32;
        let room_h = (f64::from(area.h) - 2.0 * params.outer_gap).floor() as i32;
        if min.w > 0 && r.w < min.w.min(room_w) {
            out.push(format!(
                "I-G13: {id:?} is proposed a width of {}, below its minimum {} (room for {room_w})",
                r.w, min.w
            ));
        }
        if min.h > 0 && r.h < min.h.min(room_h) && minimums_fit(model, ws.layout(), *id, area) {
            out.push(format!(
                "I-G13: {id:?} is proposed a height of {}, below its minimum {} (its column holds every minimum)",
                r.h, min.h
            ));
        }
    }
}

/// Whether the column of `id` has room for every one of its windows'
/// minimum heights (a tab needs only its own).
fn minimums_fit(model: &Model, layout: &dyn Layout, id: WindowId, area: IRect) -> bool {
    let params = model.params();
    // The column's height in the layout inside the gaps, and each window's
    // minimum there (a gap more than its tile's).
    let height = f64::from(area.h) - 2.0 * params.outer_gap + params.gap;
    let cell = |w: WindowId| {
        let min = model.window(w).map_or(0, |w| w.info.hints_within(Some(area)).0.h);
        if min > 0 {
            (f64::from(min) + params.gap).min(height)
        } else {
            0.0
        }
    };
    let column = match layout.tabs(id) {
        Some(_) => vec![id],
        None => layout.group(id),
    };
    column.into_iter().map(cell).sum::<f64>() < height - 1e-6
}

/// A window with size hints that a real one has (a settings dialog, an IDE,
/// a player of fixed size), or none.
fn hinted() -> impl Strategy<Value = OpenSpec> {
    let hints = prop_oneof![
        2 => Just((Size::default(), Size::default())),
        3 => (200..1900i32, 100..1000i32)
            .prop_map(|(w, h)| (Size::new(w, h), Size::default())),
        2 => (100..900i32, 100..700i32)
            .prop_map(|(w, h)| (Size::default(), Size::new(w, h))),
        1 => (200..800i32, 150..600i32, 0..400i32, 0..300i32).prop_map(|(w, h, dw, dh)| {
            (Size::new(w, h), Size::new(w + dw, h + dh))
        }),
        1 => arb::extreme_hints(),
    ];
    (hints, option::weighted(0.5, arb::commit_size())).prop_map(|((min, max), commit)| OpenSpec {
        parent: None,
        modal: false,
        app: None,
        title: None,
        min,
        max,
        commit,
        bare: false,
    })
}

fn hinted_step() -> impl Strategy<Value = Step> {
    let message = prop_oneof![
        Just(Message::ConsumeIntoColumn(Horizontal::Left)),
        Just(Message::ConsumeIntoColumn(Horizontal::Right)),
        Just(Message::ExpelFromColumn),
        Just(Message::ToggleTabbed),
        Just(Message::CyclePresetWidth(true)),
        Just(Message::CyclePresetHeight(true)),
        (-0.5..0.5f64).prop_map(Message::ResizeColumn),
        (0.0..1.0f64).prop_map(Message::SetWindowHeight),
        (0.0..1.2f64).prop_map(Message::SetColumnWidth),
    ];
    prop_oneof![
        3 => hinted().prop_map(Step::Open),
        4 => message.prop_map(|m| Step::Command(Command::Layout(m))),
        3 => (0..8usize, hinted()).prop_map(|(i, o)| Step::Info(i, InfoSpec::Hints(o.min, o.max))),
        1 => (0..8usize, arb::commit_size()).prop_map(|(i, s)| Step::Commit(i, s)),
        1 => (0..8usize).prop_map(Step::Close),
        1 => Just(Step::Command(Command::ToggleMaximize)),
        1 => arb::step(),
    ]
}

proptest! {
    #![proptest_config(config(64))]

    /// I-G13 (and every other invariant) where it matters: hinted windows
    /// stacked and tabbed in columns, resized, maximized, with hints that
    /// change while they are open.
    #[test]
    fn tiled_columns_keep_their_windows_within_their_hints(
        first in arb::steps(2),
        steps in vec(hinted_step(), 1..40),
    ) {
        let all: Vec<Step> = first.into_iter().chain(steps).collect();
        run(Mode::Scrolling, &all).map_err(TestCaseError::fail)?;
    }
}
