//! Scripts under the real headless limen with the real scenes: a scripted
//! layout (the shipped centred-master) chosen from the shell's socket, a
//! scripted rule floating a window, and a script added while metator runs
//! (live reload). Pictures go to `target/tmp/e2e/scripts/`.

use serde_json::Value;

use super::frames::setup;
use super::wm2::act;
use super::{Session, Setup, rect, window};

const CENTRED: &str = include_str!("../../scripts/examples/centred-master.luau");

const RULE: &str = r#"
-- A scripted rule: this app floats, 400 x 300, centred.
metator.rule(function(win)
    return win.app_id == "float-me"
end, { floating = true, size = { w = 400, h = 300 }, position = "centre" })
"#;

const LATE: &str = r#"
metator.layout("late-row", function(ctx)
    local a, n, out = ctx.area, ctx.count, {}
    for i = 1, n do out[i] = { x = a.x + a.w / n * (i - 1), y = a.y, w = a.w / n, h = a.h } end
    return out
end)
"#;

fn overlap(a: [i64; 4], b: [i64; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

#[test]
fn a_scripted_layout_and_a_scripted_rule_under_limen() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "scripts",
            limen_args: &[],
            outputs: None,
            config: "",
            scenes: Some(&scenes),
            files: &[("metator/init.luau", RULE), ("metator/centred-master.luau", CENTRED)],
            env: &[],
        },
    );
    let mut ipc = s.ipc();
    let list = ipc.request("script list");
    let names: Vec<&str> = list["scripts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["init", "centred-master"], "{list}");
    assert!(
        list["scripts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x["status"] == "running"),
        "{list}"
    );

    for (id, colour) in [("a", "c84040"), ("b", "4060c8"), ("c", "40a060"), ("d", "c89a30")] {
        s.open_window(id, colour);
    }
    act(&mut s, &mut ipc, "set-layout centred-master", |st| {
        st["layout"] == "centred-master"
    });
    let visible = |st: &Value, id: &str| window(st, id).is_some_and(|w| w["visible"] == true);
    let st = s.wait_for("the centred master", |st| {
        ["a", "b", "c", "d"].iter().all(|id| visible(st, id)) && rect(st, "a")[0] > 200
    });
    // Order a, b, c, d: a the master in the middle, b and c on the right,
    // d on the left; nothing over anything, everything on the screen.
    let [ax, _, aw, _] = rect(&st, "a");
    assert!((ax + aw / 2 - 640).abs() <= 4, "a is centred: {:?}", rect(&st, "a"));
    assert!(rect(&st, "d")[0] < ax && rect(&st, "b")[0] > ax && rect(&st, "c")[0] > ax);
    let rects: Vec<[i64; 4]> = ["a", "b", "c", "d"].iter().map(|id| rect(&st, id)).collect();
    for (i, r) in rects.iter().enumerate() {
        assert!(
            r[0] >= 0 && r[1] >= 0 && r[0] + r[2] <= 1280 && r[1] + r[3] <= 720,
            "{r:?}"
        );
        for q in &rects[i + 1..] {
            assert!(!overlap(*r, *q), "{r:?} over {q:?}");
        }
    }
    s.picture("script-centred-master");

    // d has focus (it opened last) and is a side window: grow-column
    // narrows the middle (the layout's resize hook).
    let before = rect(&st, "a")[2];
    act(&mut s, &mut ipc, "grow-column", |_| true);
    s.wait_for("a narrower", |st| rect(st, "a")[2] < before);

    // The scripted rule: floating, 400 x 300 with its frame, centred.
    s.open_window("float-me", "8a50c0");
    let deadline = std::time::Instant::now() + super::TIMEOUT;
    let w = loop {
        let state = ipc.request("state")["state"].clone();
        let found = state["windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["app_id"] == "float-me")
            .cloned();
        if let Some(w) = found.filter(|w| w["rect"] == serde_json::json!([440, 210, 400, 300])) {
            break w;
        }
        if std::time::Instant::now() > deadline {
            s.fail(&format!("float-me never got its rule's place: {}", state["windows"]));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert_eq!(w["floating"], true, "{w}");
    s.picture("script-rule-float");

    // A script written while metator runs is loaded (live reload) and its
    // layout is there to choose.
    std::fs::write(s.runtime.join("config/metator/late.luau"), LATE).unwrap();
    let deadline = std::time::Instant::now() + super::TIMEOUT;
    loop {
        let state = ipc.request("state")["state"].clone();
        if state["layouts"].as_array().unwrap().iter().any(|l| l == "late-row") {
            break;
        }
        if std::time::Instant::now() > deadline {
            s.fail(&format!("late-row never appeared: {}", state["layouts"]));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    act(&mut s, &mut ipc, "set-layout late-row", |st| st["layout"] == "late-row");
    let st = s.wait_for("a row", |st| {
        let ys: Vec<i64> = ["a", "b", "c", "d"].iter().map(|id| rect(st, id)[1]).collect();
        ys.iter().all(|y| *y == ys[0])
    });
    assert!(rect(&st, "a")[0] < rect(&st, "b")[0]);
    s.picture("script-live-reload-row");
}
