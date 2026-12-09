//! Effects over windows against the real limen (`docs/architecture.md`,
//! "Effects over windows"): `[effects]` reaches limen's windows (corners,
//! shadows, dim and opacity on the window without the focus), and
//! `window-effect` from the socket adds blur and a window shader that
//! limen compiles, on the focused window only.

use serde_json::Value;

use super::{Session, Setup, binaries, window};

const CONFIG: &str = r#"
[effects]
corner_radius = 10
shadow = true
inactive_dim = 0.3
inactive_opacity = 0.8
"#;

fn effects<'a>(state: &'a Value, app_id: &str) -> &'a Value {
    &window(state, app_id).unwrap_or_else(|| panic!("no window {app_id}"))["effects"]
}

#[test]
fn effects_reach_limen() {
    let bin = match binaries() {
        Ok(bin) => bin,
        Err(why) => {
            crate::skip::skipped(format_args!(
                "skipping the end-to-end test of effects over windows: {why}"
            ));
            return;
        }
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            env: &[],
            name: "effects",
            limen_args: &[],
            config: CONFIG,
            scenes: None,
            files: &[],
            outputs: None,
        },
    );
    s.open_window("t1", "c84040");
    s.open_window("t2", "4060c8");
    let state = s.wait_for("the effects of both windows", |st| {
        let shown = |a: &str| window(st, a).is_some_and(|w| w["effects"].is_object());
        shown("t1")
            && shown("t2")
            && effects(st, "t1")["dim"]["amount"]
                .as_f64()
                .is_some_and(|d| (d - 0.3).abs() < 0.01)
            && window(st, "t1").is_some_and(|w| w["opacity"].as_f64().is_some_and(|o| (o - 0.8).abs() < 0.02))
    });
    for app in ["t1", "t2"] {
        let fx = effects(&state, app);
        assert_eq!(fx["radii"][0].as_f64(), Some(10.0), "{app}: {fx}");
        assert!(fx["shadow"].is_object(), "{app}: {fx}");
        assert!(fx["blur"].is_null(), "{app}: {fx}");
    }
    assert!(
        effects(&state, "t2")["dim"].is_null(),
        "the focused window is not dimmed"
    );

    // One window's own, from the socket: blur, then a window shader.
    let shader = s.runtime.join("look.wgsl");
    std::fs::write(
        &shader,
        "fn window_effect(coords: vec2<f32>, w: WindowEffect) -> vec4<f32> {\n    return window_picture(coords);\n}\n",
    )
    .unwrap();
    let mut ipc = s.ipc();
    ipc.request("window-effect blur 8");
    ipc.request(&format!("window-effect shader {}", shader.display()));
    let state = s.wait_for("the focused window's blur and shader", |st| {
        let fx = effects(st, "t2");
        fx["blur"]["sigma"].as_f64() == Some(8.0) && !fx["shader"].is_null()
    });
    assert!(effects(&state, "t1")["blur"].is_null());
    assert!(effects(&state, "t1")["shader"].is_null());
    // Back to the configuration's.
    ipc.request("window-effect reset");
    s.wait_for("the focused window's own effects gone", |st| {
        let fx = effects(st, "t2");
        fx["blur"].is_null() && fx["shader"].is_null() && fx["radii"][0].as_f64() == Some(10.0)
    });
}
