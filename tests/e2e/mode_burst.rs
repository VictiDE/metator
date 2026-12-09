//! Found in a soak run: a burst of mode toggles while the scenes' renders are seconds
//! behind, as on lavapipe under load in the soak's walk (seed 931: 50
//! Super+Space without waiting, from stacking mode, three outputs; metator
//! thrown out by `wp_viewport.no_surface`, "the wl_surface was destroyed").
//!
//! Every scene's render here takes 8 s before its first frame
//! (`PLEAMAR_SLOW_FIRST_SHEET`, scaena's test hook: as a card chosen under
//! load did in the walk, "first frame 10964 ms after starting"), longer than
//! a detach's 2 s and an instance's 5 s together. A window that draws its
//! own decorations (GTK's zenity, as in the soak) has a frame in tiling
//! mode (the tiled border, its focus ring) and none in stacking mode, so
//! each toggle makes its frame or lets go of it: most are let go of before
//! their render has taken the surface, and the render takes it seconds
//! later. Before, metator destroyed such a surface as soon as its thread was
//! done with the scene, the late render set its viewport, and limen ended
//! metator's connection.

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::frames::{expected, frame_of, setup};
use super::*;
use metator::chrome::geometry::Look;

const KEY_SPACE: u32 = 57;
/// Windows that draw their own decorations.
const OWN: usize = 3;

fn own_decorations(st: &Value) -> usize {
    st["windows"]
        .as_array()
        .map_or(0, |ws| ws.iter().filter(|w| w["app_id"] == "zenity").count())
}

#[test]
fn a_burst_of_mode_toggles_while_the_scenes_are_late_keeps_metator() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "mode-burst",
            config: "mode = \"stacking\"\n",
            scenes: Some(&scenes),
            files: &[],
            env: &[("PLEAMAR_SLOW_FIRST_SHEET", "8000")],
            outputs: Some("1280x720,1024x768@1.5,1280x720@1.25"),
            limen_args: &[],
        },
    );
    let Ok(zenity) = which("zenity") else {
        crate::skip::skipped(format_args!(
            "skipping the mode burst: no zenity (a GTK client, which draws its own decorations)"
        ));
        return;
    };
    let mut ipc = s.ipc();
    for (app, color) in [("a", "c84040"), ("b", "4060c8")] {
        s.stub(app, &["--window", &format!("{app}={color}")]);
    }
    for k in 0..OWN {
        let (stdout, stderr) = super::log(&s.out, &format!("client-zenity{k}.log"));
        let child = super::command(Path::new(&zenity), &s.runtime)
            .env("WAYLAND_DISPLAY", SOCKET)
            .env("GDK_BACKEND", "wayland")
            .env("GSK_RENDERER", "cairo")
            .args(["--info", "--text", &format!("window {k}")])
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr)
            .spawn()
            .expect("starting zenity");
        s.stubs.push((format!("zenity{k}"), child));
    }
    // Framed (each frame's first picture 8 s late).
    let full = expected(Look::Full);
    s.wait_for("framed windows, and the others", |st| {
        ["a", "b"].iter().all(|w| frame_of(st, w) == Some(full)) && own_decorations(st) == OWN
    });
    assert_eq!(ipc.request("state")["state"]["mode"], "stacking");

    // 51 toggles, none waited for (three modes: stacking, scrolling,
    // tiling, stacking...).
    for _ in 0..51 {
        s.key(KEY_LEFTMETA, true);
        s.key(KEY_SPACE, true);
        s.key(KEY_SPACE, false);
        s.key(KEY_LEFTMETA, false);
    }
    // Every render woken, every scene let go of: metator stays connected all
    // along (limen's state lists it bound; `wait_for` fails if it ended).
    let until = Instant::now() + Duration::from_secs(30);
    while Instant::now() < until {
        let st = s.debug("state");
        if st["wm"]["bound"] != true {
            s.fail("limen let metator go during the burst");
        }
        if let Some(metator) = &mut s.metator
            && let Ok(Some(status)) = metator.try_wait()
        {
            s.fail(&format!("metator ended during the burst ({status})"));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let st = s.wait_for("frames again after the burst", |st| {
        st["wm"]["bound"] == true && ["a", "b"].iter().all(|w| frame_of(st, w) == Some(full))
    });
    assert_eq!(s.starts, 1, "metator was started again: {st}");
    // A multiple of three toggles: the mode it had.
    let mode = ipc.request("state")["state"]["mode"].clone();
    assert_eq!(mode, "stacking", "after 51 toggles");
    let log = std::fs::read_to_string(s.out.join("metator.log")).unwrap_or_default();
    assert!(
        !log.contains("ended the connection") && !log.contains("Protocol error"),
        "{log}"
    );
    // The test tested something: some scene was let go of before its render had.
    assert!(
        log.contains("did not let go of surface") || log.contains("had not let go"),
        "no render was late: the test did not test what it is for"
    );
}

fn which(program: &str) -> Result<String, ()> {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .map(|d| d.join(program))
        .find(|p| p.is_file())
        .map(|p| p.display().to_string())
        .ok_or(())
}
