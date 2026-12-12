//! The window menu under the real limen: opened again while it is open,
//! moved to another window and to another output's window, opened again
//! at once after Escape, with the switcher and the overview, refused while
//! an exclusive layer surface has the keyboard, and dismissed by its
//! window unmapping. Before the fix a second right click on a title bar
//! while the menu was open made limen end metator's connection
//! (`xdg_wm_base.not_the_topmost_popup`, "xdg_popup was not created on the
//! topmost popup"): metator made the new popup's grab before it destroyed
//! the old popup, which it left to the menu scene's thread.
//!
//! Every step checks that metator is still the process the test started
//! (`wait_for` fails when it exits) and that limen posted no popup error.

use serde_json::Value;

use super::frames::{KEY_ESC, KEY_LEFTALT, KEY_TAB, menu_popup, setup, shells};
use super::{BTN_LEFT, BTN_RIGHT, Session, Setup, rect, window};

/// A point of a window's title bar, `at` of the way across (away from the
/// buttons on the right).
fn title_at(state: &Value, app_id: &str, at: f64) -> (f64, f64) {
    let [x, y, w, _] = rect(state, app_id);
    let m = metator::chrome::geometry::Metrics::default();
    (x as f64 + w as f64 * at, y as f64 - f64::from(m.title) / 2.0)
}

/// The windows with a menu open.
fn menus(state: &Value) -> Vec<String> {
    state["windows"]
        .as_array()
        .map(|ws| {
            ws.iter()
                .filter_map(|w| w["app_id"].as_str())
                .filter(|id| menu_popup(state, id).is_some())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

impl Session {
    fn right_click(&mut self, at: (f64, f64)) {
        self.debug(&format!("pointer {} {}", at.0, at.1));
        self.settle();
        self.debug(&format!("button {BTN_RIGHT} press"));
        self.debug(&format!("button {BTN_RIGHT} release"));
    }

    /// limen kept metator and posted no popup error.
    fn no_popup_error(&mut self, what: &str) {
        let log = std::fs::read_to_string(self.out.join("limen.log")).unwrap_or_default();
        if log.contains("topmost popup") || log.contains("not_the_topmost") {
            self.fail(&format!("{what}: limen posted a popup error"));
        }
        if self
            .metator
            .as_mut()
            .is_none_or(|m| m.try_wait().ok().flatten().is_some())
        {
            self.fail(&format!("{what}: metator is gone"));
        }
    }

    /// The scene settled and nothing moving: where a title bar is, to click
    /// on. A state taken while the windows still move (back from the
    /// overview, a new window's place) has them somewhere they are about to
    /// leave, and a click there finds no title bar and opens no menu.
    fn still(&mut self) -> Value {
        self.wait_for("nothing to move", |st| st["motion"]["moving"] == false)
    }

    fn wait_menu_on(&mut self, what: &str, app: &str) -> Value {
        let app = app.to_owned();
        let st = self.wait_for(what, move |st| menus(st) == [app.clone()]);
        self.no_popup_error(what);
        st
    }
}

#[test]
fn the_window_menu_opens_again_and_moves_without_a_protocol_error() {
    let Some((bin, scenes)) = setup() else {
        return;
    };
    let mut s = Session::start_with(
        &bin,
        Setup {
            name: "menu",
            limen_args: &[],
            outputs: Some("1280x720,1280x720"),
            config: "mode = \"stacking\"\n",
            scenes: Some(&scenes),
            files: &[],
            env: &[],
        },
    );
    s.open_window("a", "c84040");
    s.open_window("b", "4060c8");
    let mut ipc = s.ipc();
    ipc.request("action focus-output-right");
    s.settle();
    std::thread::sleep(std::time::Duration::from_millis(200));
    s.open_window("c", "40c860");
    let titled = |st: &Value| {
        ["a", "b", "c"]
            .iter()
            .all(|w| super::frames::frame_of(st, w).is_some_and(|(o, _)| o[1] < -20))
    };
    s.wait_for("three titled frames", titled);
    let st = s.still();
    // a and b overlap (a cascade): the menu goes on the one on top, b.
    assert!(rect(&st, "c")[0] >= 1280, "c is on the right output: {st}");

    // The crash: a right click on the title bar, then another one on the
    // same title bar beside the menu.
    s.right_click(title_at(&st, "b", 0.6));
    s.wait_menu_on("the menu", "b");
    s.right_click(title_at(&st, "b", 0.15));
    s.wait_menu_on("the menu again after a second right click", "b");
    s.right_click(title_at(&st, "b", 0.6));
    s.wait_menu_on("and a third", "b");

    // On another window, on the other output, and back.
    let cc = title_at(&st, "c", 0.3);
    s.right_click(cc);
    s.wait_menu_on("the menu on the other output's window", "c");
    s.right_click(title_at(&st, "b", 0.15));
    s.wait_menu_on("back on b", "b");

    // Clicks faster than anything settles: three right clicks in a row.
    for at in [0.15, 0.6, 0.25] {
        let p = title_at(&st, "b", at);
        s.debug(&format!("pointer {} {}", p.0, p.1));
        s.debug(&format!("button {BTN_RIGHT} press"));
        s.debug(&format!("button {BTN_RIGHT} release"));
    }
    s.wait_menu_on("the menu after three quick right clicks", "b");

    // Escape and at once a right click.
    s.key(KEY_ESC, true);
    s.key(KEY_ESC, false);
    s.right_click(title_at(&st, "b", 0.6));
    s.wait_menu_on("the menu after Escape and a right click", "b");

    // The switcher while the menu is open, then the menu again.
    s.key(KEY_LEFTALT, true);
    s.key(KEY_TAB, true);
    s.key(KEY_TAB, false);
    s.wait_for("the switcher, no menu", |st| shells(st) == 1 && menus(st).is_empty());
    s.key(KEY_LEFTALT, false);
    s.wait_for("the switcher gone", |st| shells(st) == 0);
    s.no_popup_error("the switcher");
    let st = s.still();
    let top = if super::frames::focused(&st, "a") { "a" } else { "b" };
    s.right_click(title_at(&st, top, 0.6));
    s.wait_menu_on("the menu after the switcher", top);

    // The overview while the menu is open.
    ipc.request("action toggle-overview");
    s.wait_for("the overview, no menu", |st| {
        shells(st) >= super::frames::zoom_shells(1, 2) && menus(st).is_empty()
    });
    ipc.request("action toggle-overview");
    s.wait_for("the overview gone", |st| shells(st) == 0);
    s.no_popup_error("the overview");
    let st = s.still();
    s.right_click(title_at(&st, top, 0.6));
    s.wait_menu_on("the menu after the overview", top);

    // A layer surface with the keyboard exclusively (a session menu): the
    // menu open is dismissed or stays (the grab was taken before); a new
    // one is refused (popup_done at once) and metator stays.
    s.stub(
        "lock",
        &[
            "--layer",
            "lock=303030",
            "--layer-layer",
            "overlay",
            "--layer-anchor",
            "bottom,right",
            "--layer-size",
            "200x100",
            "--layer-keyboard",
            "exclusive",
            "--layer-output",
            "HEADLESS-1",
        ],
    );
    s.wait_for("the exclusive layer", |st| {
        st["layers"]
            .as_array()
            .is_some_and(|l| l.iter().any(|l| l["namespace"] == "lock"))
    });
    s.settle();
    s.right_click(title_at(&st, top, 0.15));
    s.settle();
    std::thread::sleep(std::time::Duration::from_millis(300));
    s.wait_for("no menu while the layer has the keyboard", |st| menus(st).is_empty());
    s.no_popup_error("a refused grab");
    s.right_click(title_at(&st, top, 0.6));
    s.settle();
    std::thread::sleep(std::time::Duration::from_millis(300));
    s.wait_for("still no menu", |st| menus(st).is_empty());
    s.no_popup_error("refused again");
    s.close_stub("lock");
    let st = s.still();
    s.right_click(title_at(&st, top, 0.6));
    s.wait_menu_on("the menu once the layer is gone", top);

    // The window under the menu unmaps: limen dismisses its popup; the
    // menu then opens on the other one.
    s.close_stub(top);
    s.wait_for("the menu gone with its window", |st| menus(st).is_empty());
    s.no_popup_error("the window unmapped");
    let other = if top == "a" { "b" } else { "a" };
    let st = s.still();
    s.right_click(title_at(&st, other, 0.6));
    s.wait_menu_on("the menu on the other window", other);
    // A left click on the bare desktop dismisses it.
    s.debug("pointer 1270 710");
    s.settle();
    s.debug(&format!("button {BTN_LEFT} press"));
    s.debug(&format!("button {BTN_LEFT} release"));
    s.wait_for("the menu dismissed", |st| menus(st).is_empty());
    s.no_popup_error("the end");
    assert!(window(&s.settle(), other).is_some());
}
