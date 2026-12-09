//! A look's workspace effect: with `[motion] workspace = "look"` and a plan
//! whose `workspace` hook is limen's glide, metator does not slide the
//! workspaces itself but asks limen to draw the switch (`switch_effect`),
//! told by limen that the effect is ready (`effect_hooks`). Every frame of
//! the switch is kept: some show both windows, the right output does not
//! change, limen counts one switch effect, and at rest nothing is drawn.

use std::path::Path;
use std::time::Duration;

use super::frames::setup;
use super::{Session, Setup, window};

const OUTPUTS: &str = "1280x720,1024x600";
const RIGHT: (u32, u32) = (1024, 600);
const UPPER: [u8; 3] = [0xc8, 0x40, 0x40];
const LOWER: [u8; 3] = [0x40, 0x40, 0xc8];

fn read(path: &Path) -> (u32, u32, Vec<[u8; 3]>) {
    let file = std::fs::File::open(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().expect("a PNG");
    let mut buf = vec![0; reader.output_buffer_size().expect("a size")];
    let info = reader.next_frame(&mut buf).expect("a picture");
    let channels = info.color_type.samples();
    let rgb = buf[..info.buffer_size()]
        .chunks(channels)
        .map(|p| [p[0], p[1], p[2]])
        .collect();
    (info.width, info.height, rgb)
}

fn near(p: [u8; 3], c: [u8; 3]) -> bool {
    (0..3).all(|i| p[i].abs_diff(c[i]) <= 6)
}

#[test]
fn a_look_s_switch_is_drawn_by_limen() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let plan_dir = std::env::temp_dir().join(format!("metator-look-fx-{}", std::process::id()));
    std::fs::create_dir_all(&plan_dir).unwrap();
    let plan = plan_dir.join("plan.toml");
    std::fs::write(
        &plan,
        "source = \"look:test\"\n[hooks.workspace]\nshader = \"builtin:glide\"\nduration = 400\ncurve = \"linear\"\n",
    )
    .unwrap();
    let limen_toml = format!(
        "version = 1\n[motion]\nworkspace = \"look\"\nlook_effects = \"{}\"\n",
        plan.display()
    );
    // limen's own limen.toml (a folder of its own: the session's is
    // metator's), and metator's.
    std::fs::write(plan_dir.join("limen.toml"), &limen_toml).unwrap();
    let limen_dir = plan_dir.display().to_string();
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "look-switch",
            // lavapipe on a busy machine takes longer over a frame than a
            // GPU's budget: the glide would be switched off for the session.
            limen_args: &["--config-dir", &limen_dir, "--material-budget", "1000"],
            outputs: Some(OUTPUTS),
            config: "",
            scenes: Some(&scenes),
            files: &[("limen.toml", &limen_toml)],
            env: &[],
        },
    );
    s.wait_for("the glide's pipeline", |st| {
        st["effects"]["shaders"]
            .as_str()
            .is_some_and(|t| t.contains("workspace ok"))
    });
    s.open_window("upper", "c84040");
    let mut ipc = s.ipc();
    let shown = |name: &'static str, visible: bool| {
        move |st: &serde_json::Value| window(st, name).map(|w| w["visible"] == true) == Some(visible)
    };
    ipc.request("action switch-workspace-down");
    s.wait_for("the empty workspace below", shown("upper", false));
    s.settle();
    s.open_window("lower", "4040c8");
    ipc.request("action switch-workspace-up");
    s.wait_for("back up", shown("upper", true));
    s.settle();
    std::thread::sleep(Duration::from_millis(700));
    s.settle();
    let switches = |s: &mut Session| {
        s.debug("state")["effects"]["started"]["workspace"]
            .as_u64()
            .unwrap_or(0)
    };
    let before = switches(&mut s);
    let right_before = s.out.join("look-right-before.png");
    s.debug(&format!("screenshot {} HEADLESS-2", right_before.display()));
    let (_, _, right_px) = read(&right_before);

    s.debug("record-frames");
    ipc.request("action switch-workspace-down");
    s.wait_for("the switch down", shown("upper", false));
    std::thread::sleep(Duration::from_millis(600));
    s.settle();
    let dir = s.out.join("look-frames");
    let reply = s.debug(&format!("recorded-frames {}", dir.display()));
    let (mut both, mut right_changed, mut left) = (0, 0, 0);
    for f in reply["frames"].as_array().unwrap() {
        let (w, h, px) = read(Path::new(f["path"].as_str().unwrap()));
        if (w, h) == RIGHT {
            right_changed += usize::from(px != right_px);
            continue;
        }
        left += 1;
        let upper = px.iter().any(|p| near(*p, UPPER));
        let lower = px.iter().any(|p| near(*p, LOWER));
        both += usize::from(upper && lower);
    }
    eprintln!("look switch: {left} frames of the left output, {both} with both windows");
    assert!(both > 0, "no frame shows the outgoing and the incoming window together");
    assert_eq!(right_changed, 0, "the right output changed");
    assert_eq!(switches(&mut s), before + 1, "one switch drawn by limen");
    let st = s.settle();
    assert_eq!(window(&st, "lower").map(|w| w["visible"] == true), Some(true));
    let _ = std::fs::remove_dir_all(&plan_dir);
}
