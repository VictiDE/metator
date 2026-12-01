//! The three modes: scrolling (every workspace's layout is scrolling
//! columns), tiling (each workspace its own tiling layout), stacking (free
//! windows). What switches between them, what the layout keys do in each,
//! what each workspace remembers, and a restart from a metator that had two
//! modes.

use metator::layout::{Horizontal, Kind, LayoutParams, Message};
use metator::model::{Command, Input, Mode, Model, NamedWorkspace, Resume};
use metator::rules::{Pattern, Rule};

use super::{add, command, model, w};

/// The layout of workspace `i` (from 0) of the first output.
fn layout(model: &Model, i: usize) -> &'static str {
    model.outputs()[0].workspaces[i].layout().name()
}

fn layouts(model: &Model) -> Vec<&'static str> {
    model.outputs()[0]
        .workspaces
        .iter()
        .map(|w| w.layout().name())
        .collect()
}

/// A window with limen's identifier (the state file names windows by it).
fn open(m: &mut Model, n: u64) {
    m.apply(Input::WindowOpened {
        id: w(n),
        info: metator::model::WindowInfo {
            identifier: Some(format!("limen-window-{n}")),
            ..Default::default()
        },
    });
}

/// Three windows on workspace 1, two on workspace 2, workspace 1 shown.
fn two_workspaces(mode: Mode) -> Model {
    let mut m = model(mode);
    for n in 1..=3 {
        open(&mut m, n);
    }
    command(&mut m, Command::FocusWorkspace(2));
    open(&mut m, 4);
    open(&mut m, 5);
    command(&mut m, Command::FocusWorkspace(1));
    m
}

#[test]
fn toggle_mode_goes_scrolling_tiling_stacking_scrolling() {
    let mut m = two_workspaces(Mode::Scrolling);
    assert_eq!(m.mode(), Mode::Scrolling);
    assert_eq!(layouts(&m), ["columns", "columns", "columns"]);
    command(&mut m, Command::ToggleMode);
    assert_eq!(m.mode(), Mode::Tiling);
    assert_eq!(layouts(&m), ["master-stack", "master-stack", "master-stack"]);
    assert!(m.targets().windows.values().all(|t| t.tiled));
    command(&mut m, Command::ToggleMode);
    assert_eq!(m.mode(), Mode::Stacking);
    // Stacking keeps the layouts of the mode it came from.
    assert_eq!(m.arrangement(), Mode::Tiling);
    assert_eq!(layouts(&m), ["master-stack", "master-stack", "master-stack"]);
    assert!(m.targets().windows.values().all(|t| !t.tiled));
    command(&mut m, Command::ToggleMode);
    assert_eq!(m.mode(), Mode::Scrolling);
    assert_eq!(layouts(&m), ["columns", "columns", "columns"]);
    assert_eq!(
        Mode::ALL.map(Mode::next),
        [Mode::Tiling, Mode::Stacking, Mode::Scrolling]
    );
}

#[test]
fn set_mode_goes_to_any_mode_and_again_does_nothing() {
    for from in Mode::ALL {
        for to in Mode::ALL {
            let mut m = two_workspaces(from);
            command(&mut m, Command::SetMode(to));
            assert_eq!(m.mode(), to, "{from:?} -> {to:?}");
            let before = m.targets();
            command(&mut m, Command::SetMode(to));
            assert_eq!(m.targets().windows, before.windows, "{to:?} twice");
        }
    }
}

#[test]
fn new_workspaces_get_the_layout_of_the_mode() {
    let mut m = model(Mode::Scrolling);
    add(&mut m, 1);
    assert_eq!(layouts(&m), ["columns", "columns"]);
    m.set_layouts(Kind::Spiral, &Kind::TILING);
    assert_eq!(
        layouts(&m),
        ["columns", "columns"],
        "scrolling: columns whatever the tiling default"
    );
    command(&mut m, Command::SetMode(Mode::Tiling));
    assert_eq!(layouts(&m), ["spiral", "spiral"]);
    command(&mut m, Command::FocusWorkspace(2));
    add(&mut m, 2);
    assert_eq!(layouts(&m), ["spiral", "spiral", "spiral"]);
}

#[test]
fn the_layout_keys_do_nothing_outside_tiling_mode() {
    for mode in [Mode::Scrolling, Mode::Stacking] {
        let mut m = two_workspaces(mode);
        let before = (layouts(&m), m.targets().windows);
        for forward in [true, false] {
            command(&mut m, Command::CycleLayout(forward));
            assert_eq!(m.mode(), mode, "a cycle key never leaves {mode:?}");
            assert_eq!((layouts(&m), m.targets().windows), before, "{mode:?}");
        }
    }
    // In tiling mode they go round the tiling layouts of the focused
    // workspace only, never to scrolling columns.
    let mut m = two_workspaces(Mode::Tiling);
    for _ in 0..12 {
        command(&mut m, Command::CycleLayout(true));
        assert_eq!(m.mode(), Mode::Tiling);
        assert_ne!(layout(&m, 0), "columns");
        assert_eq!(layout(&m, 1), "master-stack");
    }
}

#[test]
fn set_layout_switches_to_tiling_mode_with_that_layout() {
    for from in [Mode::Scrolling, Mode::Stacking] {
        let mut m = two_workspaces(from);
        command(&mut m, Command::SetLayout(Kind::Monocle));
        assert_eq!(m.mode(), Mode::Tiling, "from {from:?}");
        assert_eq!(layouts(&m), ["monocle", "master-stack", "master-stack"]);
        assert_eq!(m.focus(), Some(w(3)), "focus stays");
    }
    // In tiling mode it changes the focused workspace's layout only.
    let mut m = two_workspaces(Mode::Tiling);
    command(&mut m, Command::SetLayout(Kind::Grid));
    assert_eq!(layouts(&m), ["grid", "master-stack", "master-stack"]);
}

#[test]
fn set_layout_columns_is_scrolling_mode() {
    for from in [Mode::Tiling, Mode::Stacking] {
        let mut m = two_workspaces(from);
        command(&mut m, Command::SetLayout(Kind::Columns));
        assert_eq!(m.mode(), Mode::Scrolling, "from {from:?}");
        assert_eq!(layouts(&m), ["columns", "columns", "columns"]);
    }
}

#[test]
fn each_workspace_keeps_its_tiling_layout_through_scrolling() {
    let mut m = two_workspaces(Mode::Tiling);
    command(&mut m, Command::SetLayout(Kind::Grid));
    command(&mut m, Command::FocusWorkspace(2));
    command(&mut m, Command::SetLayout(Kind::Spiral));
    command(&mut m, Command::FocusWorkspace(1));
    assert_eq!(layouts(&m), ["grid", "spiral", "master-stack"]);
    command(&mut m, Command::SetMode(Mode::Scrolling));
    assert_eq!(layouts(&m), ["columns", "columns", "columns"]);
    command(&mut m, Command::SetMode(Mode::Stacking));
    command(&mut m, Command::SetMode(Mode::Tiling));
    assert_eq!(layouts(&m), ["grid", "spiral", "master-stack"]);
    // toggle-mode from scrolling finds them too.
    command(&mut m, Command::SetMode(Mode::Scrolling));
    command(&mut m, Command::ToggleMode);
    assert_eq!(layouts(&m), ["grid", "spiral", "master-stack"]);
}

#[test]
fn columns_come_back_after_tiling_while_the_windows_are_the_same() {
    let mut m = model(Mode::Scrolling);
    for n in 1..=4 {
        add(&mut m, n);
    }
    // Window 4 into window 3's column, tabbed; window 2's column wider.
    command(&mut m, Command::Layout(Message::ConsumeIntoColumn(Horizontal::Left)));
    command(&mut m, Command::Layout(Message::ToggleTabbed));
    command(&mut m, Command::FocusWindow(w(2)));
    command(&mut m, Command::Layout(Message::ResizeColumn(0.2)));
    let before = m.targets();
    let tabs = m.tabs(w(3));
    assert!(tabs.is_some());
    for via in [Mode::Tiling, Mode::Stacking] {
        command(&mut m, Command::SetMode(via));
        command(&mut m, Command::SetMode(Mode::Scrolling));
        let after = m.targets();
        assert_eq!(after.windows, before.windows, "through {via:?}");
        assert_eq!(after.focus, before.focus);
        assert_eq!(m.tabs(w(3)), tabs);
    }
    // A window that came meanwhile joins next to its neighbour in the
    // order; the others keep their columns.
    command(&mut m, Command::SetMode(Mode::Tiling));
    add(&mut m, 5);
    command(&mut m, Command::SetMode(Mode::Scrolling));
    let after = m.targets();
    assert_eq!(m.tabs(w(3)), tabs, "the tabbed column is still one");
    assert_eq!(
        after.windows[&w(2)].rect.unwrap().w,
        before.windows[&w(2)].rect.unwrap().w
    );
}

#[test]
fn order_and_focus_stay_across_every_switch() {
    let mut m = two_workspaces(Mode::Scrolling);
    command(&mut m, Command::FocusWindow(w(2)));
    let order = |m: &Model| m.outputs()[0].workspaces[0].layout().windows();
    let before = order(&m);
    for mode in [
        Mode::Tiling,
        Mode::Stacking,
        Mode::Scrolling,
        Mode::Stacking,
        Mode::Tiling,
    ] {
        command(&mut m, Command::SetMode(mode));
        assert_eq!(m.focus(), Some(w(2)), "{mode:?}");
        assert_eq!(order(&m), before, "{mode:?}");
    }
}

#[test]
fn the_strip_is_scrolling_modes_only() {
    let mut m = two_workspaces(Mode::Scrolling);
    assert!(m.strip_view().is_some());
    command(&mut m, Command::SetMode(Mode::Tiling));
    assert!(m.strip_view().is_none());
    command(&mut m, Command::SetMode(Mode::Stacking));
    assert!(m.strip_view().is_none());
}

#[test]
fn a_rule_chooses_the_tiling_layout_and_never_the_mode() {
    let rule = |kind: Kind| Rule {
        app_id: Some(Pattern::parse("foot").unwrap()),
        layout: Some(kind),
        ..Rule::default()
    };
    let foot = |m: &mut Model, n: u64| {
        m.apply(Input::WindowOpened {
            id: w(n),
            info: metator::model::WindowInfo {
                app_id: Some("foot".into()),
                ..Default::default()
            },
        })
    };
    // Scrolling: the workspace stays columns; tiling mode shows monocle.
    let mut m = model(Mode::Scrolling);
    m.apply(Input::Rules(vec![rule(Kind::Monocle)]));
    foot(&mut m, 1);
    assert_eq!((m.mode(), layout(&m, 0)), (Mode::Scrolling, "columns"));
    command(&mut m, Command::SetMode(Mode::Tiling));
    assert_eq!(layouts(&m), ["monocle", "master-stack"]);
    // Tiling: at once.
    let mut m = model(Mode::Tiling);
    m.apply(Input::Rules(vec![rule(Kind::Grid)]));
    foot(&mut m, 1);
    assert_eq!(layout(&m, 0), "grid");
    // "columns" (an older file's) leaves the workspace as it is, in either.
    for mode in [Mode::Scrolling, Mode::Tiling] {
        let mut m = model(mode);
        m.apply(Input::Rules(vec![rule(Kind::Columns)]));
        foot(&mut m, 1);
        assert_eq!(m.mode(), mode);
        let expected = if mode == Mode::Tiling {
            "master-stack"
        } else {
            "columns"
        };
        assert_eq!(layout(&m, 0), expected);
    }
}

#[test]
fn a_named_workspaces_layout_is_its_tiling_layout() {
    let named = || {
        vec![NamedWorkspace {
            name: "web".into(),
            output: None,
            layout: Some(Kind::Monocle),
        }]
    };
    let mut m = Model::new(Mode::Scrolling, LayoutParams::default());
    m.set_named_workspaces(named());
    m.apply(Input::OutputAdded {
        id: metator::model::OutputId(1),
        key: "DP-1".into(),
        area: super::SCREEN,
    });
    assert_eq!(layout(&m, 0), "columns");
    command(&mut m, Command::SetMode(Mode::Tiling));
    assert_eq!(layout(&m, 0), "monocle");
    let mut m = Model::new(Mode::Tiling, LayoutParams::default());
    m.set_named_workspaces(named());
    m.apply(Input::OutputAdded {
        id: metator::model::OutputId(1),
        key: "DP-1".into(),
        area: super::SCREEN,
    });
    assert_eq!(layout(&m, 0), "monocle");
}

#[test]
fn columns_are_never_the_tiling_default_or_in_the_cycle() {
    let mut m = model(Mode::Tiling);
    m.set_layouts(Kind::Columns, &[Kind::Columns]);
    assert_eq!(m.default_layout(), Kind::MasterStack);
    add(&mut m, 1);
    command(&mut m, Command::CycleLayout(true));
    assert_eq!(layout(&m, 0), "monocle", "the whole tiling cycle");
}

/// A restart as the connection makes it: the outputs, every window with
/// the tag the old metator kept (written and read as on the wire), then
/// the state file through JSON (none: `file` false).
fn restart(old: &mut Model, start: Mode, file: Option<Resume>) -> Model {
    use metator::wire::{read_tag, write_tag};
    let targets = old.targets();
    let mut m = Model::new(start, LayoutParams::default());
    for o in old.outputs() {
        m.apply(Input::OutputAdded {
            id: o.id,
            key: o.key.clone(),
            area: o.area,
        });
    }
    for &id in &targets.stack {
        let window = old.window(id).unwrap();
        let tag = read_tag(&write_tag(&old.tag_of(id).unwrap())).unwrap();
        m.apply(Input::WindowAdopted {
            id,
            info: window.info.clone(),
        });
        m.apply(Input::Restore {
            id,
            place: Some((tag.output, tag.index)),
            name: tag.name,
            shown: targets.windows[&id].visible,
            minimized: tag.minimized,
            saved: tag.saved.map(Box::new),
        });
    }
    if let Some(focus) = old.focus() {
        m.apply(Input::WindowClicked { id: focus });
    }
    let file = file.map(|r| serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap());
    m.apply(Input::Resume(Box::new(file.unwrap_or_default())));
    m
}

#[test]
fn a_restart_keeps_every_mode() {
    for mode in Mode::ALL {
        for over in [Mode::Scrolling, Mode::Tiling] {
            let mut old = two_workspaces(over);
            command(&mut old, Command::SetLayout(Kind::Grid));
            command(&mut old, Command::SetMode(over));
            command(&mut old, Command::SetMode(mode));
            let file = old.resume_state();
            for (start, kept) in [(Mode::Scrolling, Some(file.clone())), (Mode::Stacking, None)] {
                let mut new = restart(&mut old, start, kept);
                assert_eq!(new.mode(), mode, "{mode:?} over {over:?} from {start:?}");
                assert_eq!(new.arrangement(), old.arrangement());
                assert_eq!(layouts(&new), layouts(&old), "{mode:?} over {over:?}");
                let shown = |m: &mut Model| -> Vec<_> {
                    m.targets()
                        .windows
                        .into_iter()
                        .map(|(id, t)| (id, t.rect, t.visible, t.tiled))
                        .collect()
                };
                assert_eq!(shown(&mut new), shown(&mut old), "{mode:?} over {over:?}");
                // Tiling mode after it finds workspace 1's grid: its tag
                // says it in tiling mode (and stacking over tiling), the
                // state file's earlier layouts otherwise.
                command(&mut new, Command::SetMode(Mode::Tiling));
                if old.arrangement() == Mode::Tiling || start == Mode::Scrolling {
                    assert_eq!(layout(&new, 0), "grid", "{mode:?} over {over:?}");
                }
            }
        }
    }
}

#[test]
fn the_state_file_says_tiling_for_scrolling_as_older_metators_wrote_it() {
    let mut m = two_workspaces(Mode::Scrolling);
    m.targets();
    let json = serde_json::to_value(m.resume_state()).unwrap();
    assert_eq!(json["mode"], "tiling");
    assert_eq!(json["arrangement"], "scrolling");
    command(&mut m, Command::SetMode(Mode::Tiling));
    let json = serde_json::to_value(m.resume_state()).unwrap();
    assert_eq!(
        (&json["mode"], &json["arrangement"]),
        (&"tiling".into(), &"tiling".into())
    );
    command(&mut m, Command::SetMode(Mode::Stacking));
    let json = serde_json::to_value(m.resume_state()).unwrap();
    assert_eq!(
        (&json["mode"], &json["arrangement"]),
        (&"stacking".into(), &"tiling".into())
    );
}

/// A tag as a metator with two modes wrote it, for a window of the first
/// output's workspace `index`.
fn old_tag(index: usize, mode: &str, layout: &str) -> String {
    format!("metator ws=DP-1:{index} v=2 on mode={mode} lay={layout} col=0,0 h=1 act seen=0")
}

fn restore_from_old_tags(start: Mode, tags: &[(u64, String)], file: Option<&str>) -> Model {
    let mut m = Model::new(start, LayoutParams::default());
    m.apply(Input::OutputAdded {
        id: metator::model::OutputId(1),
        key: "DP-1".into(),
        area: super::SCREEN,
    });
    for (n, text) in tags {
        let tag = metator::wire::read_tag(text).expect("an older tag reads");
        m.apply(Input::WindowAdopted {
            id: w(*n),
            info: Default::default(),
        });
        m.apply(Input::Restore {
            id: w(*n),
            place: Some((tag.output, tag.index)),
            name: tag.name,
            shown: true,
            minimized: tag.minimized,
            saved: tag.saved.map(Box::new),
        });
    }
    let resume: Resume = file.map(|f| serde_json::from_str(f).unwrap()).unwrap_or_default();
    m.apply(Input::Resume(Box::new(resume)));
    m
}

#[test]
fn an_older_metators_tiling_with_columns_is_scrolling() {
    for start in Mode::ALL {
        let m = restore_from_old_tags(start, &[(1, old_tag(0, "tiling", "columns"))], None);
        assert_eq!((m.mode(), layout(&m, 0)), (Mode::Scrolling, "columns"), "{start:?}");
        let m = restore_from_old_tags(start, &[(1, old_tag(0, "stacking", "columns"))], None);
        assert_eq!((m.mode(), m.arrangement()), (Mode::Stacking, Mode::Scrolling));
        // Its tiling with another layout is tiling.
        let m = restore_from_old_tags(start, &[(1, old_tag(0, "tiling", "monocle"))], None);
        assert_eq!((m.mode(), layout(&m, 0)), (Mode::Tiling, "monocle"));
    }
}

#[test]
fn an_older_metators_workspaces_of_both_kinds_follow_the_first_tag() {
    // Workspace 1 scrolling columns, workspace 2 monocle, in its tiling
    // mode: scrolling (the first tag), and workspace 2's monocle is its
    // tiling layout.
    let tags = [
        (1, old_tag(0, "tiling", "columns")),
        (2, "metator ws=DP-1:1 v=2 mode=tiling lay=monocle seen=0".to_owned()),
    ];
    let mut m = restore_from_old_tags(Mode::Scrolling, &tags, None);
    assert_eq!(m.mode(), Mode::Scrolling);
    assert_eq!(layouts(&m), ["columns", "columns", "columns"]);
    command(&mut m, Command::SetMode(Mode::Tiling));
    assert_eq!(layouts(&m), ["master-stack", "monocle", "master-stack"]);
}

#[test]
fn an_older_state_file_without_windows_is_read_by_its_layouts() {
    let file = |mode: &str, layout: &str| {
        format!(
            r#"{{"mode":"{mode}","focused_output":"DP-1","outputs":[{{"key":"DP-1","previous":null,"shown_empty":null,
            "workspaces":[{{"at":{{"name":null,"last":true,"shown":true}},"layout":"{layout}","shape":null}}]}}]}}"#
        )
    };
    let m = restore_from_old_tags(Mode::Stacking, &[], Some(&file("tiling", "columns")));
    assert_eq!(m.mode(), Mode::Scrolling);
    let m = restore_from_old_tags(Mode::Scrolling, &[], Some(&file("tiling", "spiral")));
    assert_eq!((m.mode(), layout(&m, 0)), (Mode::Tiling, "spiral"));
    let m = restore_from_old_tags(Mode::Scrolling, &[], Some(&file("stacking", "columns")));
    assert_eq!((m.mode(), m.arrangement()), (Mode::Stacking, Mode::Scrolling));
}

#[test]
fn tags_name_the_mode_and_an_older_metator_reads_them_as_its_own() {
    let mut m = two_workspaces(Mode::Scrolling);
    m.targets();
    let text = metator::wire::write_tag(&m.tag_of(w(1)).unwrap());
    assert!(text.contains(" mode=scrolling lay=columns"), "{text}");
    command(&mut m, Command::SetMode(Mode::Tiling));
    let text = metator::wire::write_tag(&m.tag_of(w(1)).unwrap());
    assert!(text.contains(" mode=tiling lay=master-stack"), "{text}");
}
