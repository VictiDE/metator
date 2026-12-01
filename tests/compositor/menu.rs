//! The window menu as an `xdg_popup` with a grab, against the fake's
//! xdg-shell (`popups.rs`), which answers as limen does: a grab beside an
//! open grabbing popup is `xdg_wm_base.not_the_topmost_popup`, the end of
//! the connection. A second right click on a title bar while the menu was
//! open did exactly that (metator destroyed the old popup only once its
//! scene had let go of the surface, on a thread, later; the new popup
//! grabbed first). The stage here lets go of surfaces only when the test
//! says, as scaena's does whenever it gets round to it.
//!
//! - Directed: a second right click, right clicks on two windows, Escape
//!   and a right click at once, a refused grab (`popup_done` at once), a
//!   window that unmaps under its menu.
//! - Generated: sequences of right clicks, keys, picks, presses elsewhere,
//!   the switcher and the overview, an exclusive layer surface coming and
//!   going, windows opening and unmapping, outputs, mode switches,
//!   fullscreen, a menu scene that dies, and the stopped scenes letting go
//!   at any point. After every step: no protocol error, at most one open
//!   grabbing popup, no popup outliving its frame.

use proptest::prelude::*;
use wayland_protocols::xdg::shell::server::xdg_wm_base::XdgWmBase;
use wayland_server::protocol::wl_compositor::WlCompositor;
use wayland_server::protocol::wl_seat::WlSeat;

use metator::chrome::stage::StageEvent;

use super::fake::{Fake, Req};
use super::frames::Shared;
use super::{Harness, desktop};

const BTN_LEFT: u32 = 272;
const BTN_RIGHT: u32 = 273;
const KEY_ESC: u32 = 1;
const KEY_ENTER: u32 = 28;
const KEY_DOWN: u32 = 108;
/// Keysyms and masks of the default bindings.
const TAB: u32 = 0xff09;
const ALT: u32 = 8;
const SUPER: u32 = 64;
const SPACE: u32 = 0x20;
const SHIFT: u32 = 1;
const KEY_F: u32 = 0x66;
const CTRL: u32 = 4;
const RIGHT: u32 = 0xff53;
const LEFT: u32 = 0xff51;

impl Harness {
    /// metator with the test stage (stops deferred), a `wl_seat` with a
    /// pointer and a keyboard, xdg-shell, and `outputs` outputs side by
    /// side.
    fn with_menu(outputs: usize) -> (Harness, Shared) {
        Harness::with_menu_and(outputs, |_| {})
    }

    /// [`Harness::with_menu`] with more options set by `setup`.
    fn with_menu_and(outputs: usize, setup: impl FnOnce(&mut metator::Options) + Send + 'static) -> (Harness, Shared) {
        let mut h = Harness::new();
        h.fake.seat_pointer = true;
        h.handle.create_global::<Fake, WlCompositor, ()>(6, ());
        h.handle.create_global::<Fake, WlSeat, ()>(7, ());
        h.handle.create_global::<Fake, XdgWmBase, ()>(6, ());
        h.globals += 3;
        let shared = Shared::default();
        shared.defer_stops();
        h.connect_stage(shared.clone(), setup);
        desktop(&mut h);
        for i in 1..outputs as i32 {
            h.add_output(30 + i as u32, (1920 * i, 0, 1920, 1080), (1920 * i, 40, 1920, 1040));
        }
        h.pump_until("a keyboard and a pointer", |f| {
            !f.keyboards.is_empty() && !f.pointers.is_empty()
        });
        (h, shared)
    }

    /// A window, given the size it is proposed, so its frame is drawn.
    fn framed_window(&mut self, name: &str) {
        self.add_window(name);
        self.update();
        self.resize(name, 600, 500);
        self.update();
    }

    /// Pumps for a moment: metator reads what it was sent (and the stage's
    /// events) and answers, in whatever order its loop takes them.
    fn quiet(&mut self) {
        let until = std::time::Instant::now() + std::time::Duration::from_millis(8);
        while std::time::Instant::now() < until {
            self.pump();
            assert!(self.fake.errors.is_empty(), "protocol errors: {:?}", self.fake.errors);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// A right click on a window's frame: the press reaches the frame (the
    /// grab lets presses on its own client's surfaces through), and the
    /// frame's scene asks for the menu, as victi-shell's frame does.
    /// False if the window has no frame now.
    fn right_click(&mut self, stage: &Shared, name: &str) -> bool {
        let Some(surface) = frame_surface(&self.fake.log, name) else {
            return false;
        };
        let Some(scene) = stage.last_scene_on(surface) else {
            return false;
        };
        let seen = stage.log.lock().unwrap().buttons.len();
        self.fake.pointer_enter(surface, 40.0, 6.0);
        self.fake.pointer_button(BTN_RIGHT, true);
        self.fake.pointer_button(BTN_RIGHT, false);
        // The scene asks once it has heard the press, which metator hands
        // it as it reads it.
        let pressed = |stage: &Shared| stage.log.lock().unwrap().buttons[seen..].contains(&(scene, BTN_RIGHT, false));
        self.pump_until("the frame's scene to hear the right click", |_| pressed(stage));
        stage.send(scene, StageEvent::Menu);
        self.quiet();
        true
    }

    /// A key on the popup that has the keyboard.
    fn tap(&mut self, code: u32) {
        self.fake.keyboard_key(code, true);
        self.fake.keyboard_key(code, false);
        self.quiet();
    }

    /// The checks after every step.
    fn menu_checks(&self, at: &str) {
        let f = &self.fake;
        assert!(f.errors.is_empty(), "{at}: protocol errors {:?}", f.errors);
        assert!(
            f.popup_violations.is_empty(),
            "{at}: {:?}\n{:?}",
            f.popup_violations,
            super::popups::describe(&f.popups)
        );
        assert!(
            f.grab_chain().len() <= 1,
            "{at}: more than one grabbing popup open: {:?}",
            super::popups::describe(&f.popups)
        );
    }
}

/// The surface of the window's decoration now, if it has one.
fn frame_surface(log: &[Req], name: &str) -> Option<u32> {
    let made = log
        .iter()
        .rposition(|r| matches!(r, Req::Decoration(w, _) if w == name))?;
    if log[made..]
        .iter()
        .any(|r| matches!(r, Req::DecorationDestroyed(w) if w == name))
    {
        return None;
    }
    match &log[made] {
        Req::Decoration(_, surface) => Some(*surface),
        _ => None,
    }
}

/// The popups open now (not destroyed, not dismissed), with their parents.
fn open_menus(f: &Fake) -> Vec<(usize, Option<String>)> {
    f.popups
        .iter()
        .enumerate()
        .filter(|(_, p)| p.open())
        .map(|(i, p)| (i, p.parent.clone()))
        .collect()
}

#[test]
fn a_second_right_click_on_the_title_bar_opens_the_menu_again() {
    let (mut h, stage) = Harness::with_menu(1);
    h.framed_window("w1");
    assert!(h.right_click(&stage, "w1"));
    h.update();
    assert_eq!(open_menus(&h.fake), [(0, Some("w1".into()))]);
    assert_eq!(h.fake.popup_log.grabs, [0], "the menu holds the grab");
    // Its scene still holds the surface (scaena lets go later): the popup
    // must go anyway before the next one grabs.
    assert!(h.right_click(&stage, "w1"));
    h.update();
    h.menu_checks("the second right click");
    assert!(h.fake.popups[0].destroyed, "the first popup went");
    assert_eq!(open_menus(&h.fake), [(1, Some("w1".into()))]);
    assert_eq!(h.fake.popup_log.grabs, [0, 1]);
    assert!(
        stage.holding() > 0,
        "the first menu's scene had not let go of its surface"
    );
    let surface = h.fake.popups[0].surface;
    assert!(!h.fake.log.contains(&Req::SurfaceDestroyed(surface)));
    // Its surface goes once the scene lets go of it.
    stage.let_go(usize::MAX);
    h.quiet();
    assert!(h.fake.log.contains(&Req::SurfaceDestroyed(surface)));
    // And again, a third time, quickly: no update between the clicks.
    assert!(h.right_click(&stage, "w1"));
    assert!(h.right_click(&stage, "w1"));
    h.update();
    h.update();
    h.menu_checks("two more right clicks");
    assert_eq!(open_menus(&h.fake).len(), 1, "{:?}", open_menus(&h.fake));
}

/// The frame's scene asks for the menu on its own time: by then the pointer
/// may have left the frame (for another window's frame, or the menu an
/// earlier press opened). The menu still opens on the frame that was
/// pressed, at the press, its grab with the press's serial. Before, it was
/// not opened ("the pointer is not on its frame"): three quick right clicks
/// under load left no menu (the e2e window menu test, 2026-12-01).
#[test]
fn the_menu_opens_at_the_press_that_asked_for_it_wherever_the_pointer_went() {
    let (mut h, stage) = Harness::with_menu(1);
    h.framed_window("w1");
    h.framed_window("w2");
    let pressed_frame = frame_surface(&h.fake.log, "w1").unwrap();
    let other_frame = frame_surface(&h.fake.log, "w2").unwrap();
    let scene = stage.last_scene_on(pressed_frame).unwrap();
    let seen = stage.log.lock().unwrap().buttons.len();
    h.fake.pointer_enter(pressed_frame, 40.0, 6.0);
    h.fake.pointer_button(BTN_RIGHT, true);
    h.fake.pointer_button(BTN_RIGHT, false);
    let heard = |stage: &Shared| stage.log.lock().unwrap().buttons[seen..].contains(&(scene, BTN_RIGHT, false));
    h.pump_until("the frame's scene to hear the right click", |_| heard(&stage));
    // The pointer goes on before the scene asks.
    h.fake.pointer_enter(other_frame, 100.0, 6.0);
    h.quiet();
    stage.send(scene, StageEvent::Menu);
    h.quiet();
    h.update();
    h.menu_checks("a menu asked for once the pointer had left the frame");
    assert_eq!(open_menus(&h.fake), [(0, Some("w1".into()))]);
    assert_eq!(h.fake.popup_log.grabs, [0], "the menu holds the grab");
}

#[test]
fn a_right_click_on_another_window_moves_the_menu_there() {
    let (mut h, stage) = Harness::with_menu(2);
    h.framed_window("a");
    // The second output, and a window there.
    h.press(RIGHT, SUPER | CTRL);
    h.update();
    h.framed_window("b");
    assert!(h.right_click(&stage, "a"));
    h.update();
    assert_eq!(open_menus(&h.fake), [(0, Some("a".into()))]);
    assert!(h.right_click(&stage, "b"));
    h.update();
    h.menu_checks("a menu on the other output's window");
    assert_eq!(open_menus(&h.fake), [(1, Some("b".into()))]);
    assert!(h.right_click(&stage, "a"));
    h.update();
    h.menu_checks("and back");
    assert_eq!(open_menus(&h.fake), [(2, Some("a".into()))]);
}

/// The shell sees the menu open (`overlays.menu`: its output and window),
/// and closed again.
#[test]
fn the_shell_sees_the_window_menu() {
    let path = super::features::socket_path("menu-overlay");
    let socket = path.clone();
    let (mut h, stage) = Harness::with_menu_and(1, move |o| o.ipc_socket = Some(socket));
    let mut ipc = super::features::Ipc::connect(&path);
    h.framed_window("w1");
    let menu = |ipc: &mut super::features::Ipc| ipc.request("state")["state"]["overlays"]["menu"].clone();
    assert_eq!(
        menu(&mut ipc),
        serde_json::json!({"open": false, "output": null, "window": null})
    );
    assert!(h.right_click(&stage, "w1"));
    h.update();
    assert_eq!(
        menu(&mut ipc),
        serde_json::json!({"open": true, "output": "wl_output-30", "window": "w1"})
    );
    h.tap(KEY_ESC);
    h.update();
    assert_eq!(menu(&mut ipc)["open"], false);
    h.menu_checks("the menu closed");
}

#[test]
fn escape_and_a_right_click_at_once() {
    let (mut h, stage) = Harness::with_menu(1);
    h.framed_window("w1");
    assert!(h.right_click(&stage, "w1"));
    h.update();
    h.tap(KEY_ESC);
    assert!(h.right_click(&stage, "w1"));
    h.update();
    h.menu_checks("Escape, then a right click");
    assert_eq!(open_menus(&h.fake), [(1, Some("w1".into()))]);
}

#[test]
fn a_refused_grab_closes_the_menu_and_the_next_one_opens() {
    let (mut h, stage) = Harness::with_menu(1);
    h.framed_window("w1");
    // A layer surface holds the keyboard exclusively: limen refuses the
    // grab with popup_done at once.
    h.fake.refuse_grabs = true;
    assert!(h.right_click(&stage, "w1"));
    h.update();
    h.quiet();
    h.menu_checks("a refused grab");
    assert_eq!(h.fake.popup_log.refused, [0]);
    assert!(h.fake.popups[0].destroyed, "metator let go of the dismissed popup");
    assert!(h.right_click(&stage, "w1"));
    h.update();
    h.quiet();
    h.menu_checks("refused again");
    h.fake.refuse_grabs = false;
    assert!(h.right_click(&stage, "w1"));
    h.update();
    h.menu_checks("granted");
    assert_eq!(open_menus(&h.fake), [(2, Some("w1".into()))]);
}

#[test]
fn a_window_that_unmaps_under_its_menu_takes_it_along() {
    let (mut h, stage) = Harness::with_menu(1);
    h.framed_window("a");
    h.framed_window("b");
    assert!(h.right_click(&stage, "a"));
    h.update();
    // limen dismisses the popups of a window that unmaps, and says it
    // closed.
    h.fake.dismiss_popups_of("a");
    h.close("a");
    h.update();
    h.menu_checks("a closed");
    assert!(h.fake.popups[0].destroyed);
    assert!(h.right_click(&stage, "b"));
    h.update();
    h.menu_checks("b's menu");
    assert_eq!(open_menus(&h.fake), [(1, Some("b".into()))]);
}

#[test]
fn the_menu_goes_before_its_frame() {
    let (mut h, stage) = Harness::with_menu(1);
    h.framed_window("w1");
    h.framed_window("w2");
    // The frame's scene dies: the frame is made again, its menu goes first.
    assert!(h.right_click(&stage, "w1"));
    h.update();
    let frame = frame_surface(&h.fake.log, "w1").unwrap();
    let scene = stage.last_scene_on(frame).unwrap();
    stage.send(scene, StageEvent::Lost("broken on purpose".into()));
    h.settle_stage();
    h.update();
    h.update();
    h.menu_checks("the frame's scene died");
    assert!(h.fake.popups[0].destroyed);
    // The window closes without limen dismissing the popup first (it
    // does, but the close may be read first): the popup goes before the
    // decoration all the same.
    assert!(h.right_click(&stage, "w2"));
    h.update();
    assert_eq!(open_menus(&h.fake), [(1, Some("w2".into()))]);
    h.close("w2");
    let log = h.update();
    h.menu_checks("w2 closed");
    assert!(log.contains(&Req::DecorationDestroyed("w2".into())), "{log:?}");
    assert!(h.fake.popups[1].destroyed);
}

/// One thing the user, a client or the compositor does.
#[derive(Debug, Clone)]
enum Step {
    /// A right click on the title bar of the n-th live window.
    RightClick(usize),
    /// A key on whatever has the keyboard.
    Escape,
    Down,
    Return,
    /// A left click on a row of the open menu.
    ClickRow(usize),
    /// A press on another client or the desktop: limen dismisses the grab.
    PressElsewhere,
    /// Alt+Tab, Alt let go when its card has the keyboard.
    Switcher,
    /// Super+Tab.
    Overview,
    /// A layer surface with the keyboard exclusively comes or goes.
    ExclusiveLayer(bool),
    OpenWindow,
    /// The n-th live window unmaps (limen dismisses its popups).
    Unmap(usize),
    /// Super+Ctrl+Left or Right.
    FocusOutput(bool),
    /// Super+Space.
    ToggleMode,
    /// Super+Shift+F.
    Fullscreen,
    /// The menu's scene dies (its render failed).
    MenuSceneDies,
    /// Stopped scenes let go of their surfaces.
    LetGo(usize),
    Update,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        6 => (0..4usize).prop_map(Step::RightClick),
        2 => Just(Step::Escape),
        1 => Just(Step::Down),
        1 => Just(Step::Return),
        2 => (0..9usize).prop_map(Step::ClickRow),
        2 => Just(Step::PressElsewhere),
        1 => Just(Step::Switcher),
        1 => Just(Step::Overview),
        1 => any::<bool>().prop_map(Step::ExclusiveLayer),
        1 => Just(Step::OpenWindow),
        1 => (0..4usize).prop_map(Step::Unmap),
        1 => any::<bool>().prop_map(Step::FocusOutput),
        1 => Just(Step::ToggleMode),
        1 => Just(Step::Fullscreen),
        1 => Just(Step::MenuSceneDies),
        2 => (1..4usize).prop_map(Step::LetGo),
        6 => Just(Step::Update),
    ]
}

fn cases() -> u32 {
    std::env::var("METATOR_PROPTEST_CASES")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(24)
}

/// The live windows, in the order they opened.
fn live(h: &Harness) -> Vec<String> {
    h.fake
        .windows
        .iter()
        .filter(|(_, w)| !w.closed)
        .map(|(n, _)| n.clone())
        .collect()
}

fn run(steps: &[Step]) {
    let (mut h, stage) = Harness::with_menu(2);
    let mut made = 0;
    for _ in 0..2 {
        h.framed_window(&format!("w{made}"));
        made += 1;
    }
    let card = metator::chrome::menu::Card::menu(11.0);
    for (n, step) in steps.iter().enumerate() {
        let windows = live(&h);
        match step {
            Step::RightClick(i) => {
                if let Some(w) = windows.get(i % windows.len().max(1)) {
                    h.right_click(&stage, w);
                }
            }
            Step::Escape => h.tap(KEY_ESC),
            Step::Down => h.tap(KEY_DOWN),
            Step::Return => h.tap(KEY_ENTER),
            Step::ClickRow(row) => {
                if let Some(&i) = h.fake.grab_chain().last() {
                    let surface = h.fake.popups[i].surface;
                    let y = f64::from(card.pad + card.row * *row as i32 + card.row / 2);
                    h.fake.pointer_enter(surface, 20.0, y);
                    h.fake.pointer_button(BTN_LEFT, true);
                    h.fake.pointer_button(BTN_LEFT, false);
                    h.quiet();
                }
            }
            Step::PressElsewhere => {
                h.fake.dismiss_popups();
                h.quiet();
            }
            Step::Switcher => {
                h.press(TAB, ALT);
                let log = h.update();
                // Its card gets the keyboard with Alt already up: it
                // switches and closes.
                if let Some(surface) = log.iter().rev().find_map(|r| match r {
                    Req::ShellSurface(_, s) => Some(*s),
                    _ => None,
                }) {
                    h.fake.keyboard_enter(surface, 0);
                    h.quiet();
                }
            }
            Step::Overview => h.press(TAB, SUPER),
            Step::ExclusiveLayer(on) => h.fake.refuse_grabs = *on,
            Step::OpenWindow => {
                h.framed_window(&format!("w{made}"));
                made += 1;
            }
            Step::Unmap(i) => {
                if windows.len() > 1 {
                    let w = windows[i % windows.len()].clone();
                    h.fake.dismiss_popups_of(&w);
                    h.close(&w);
                    h.quiet();
                }
            }
            Step::FocusOutput(right) => h.press(if *right { RIGHT } else { LEFT }, SUPER | CTRL),
            Step::ToggleMode => h.press(SPACE, SUPER),
            Step::Fullscreen => h.press(KEY_F, SUPER | SHIFT),
            Step::MenuSceneDies => {
                if let Some(&i) = h.fake.grab_chain().last()
                    && let Some(scene) = stage.last_scene_on(h.fake.popups[i].surface)
                {
                    stage.send(scene, StageEvent::Lost("broken on purpose".into()));
                    h.quiet();
                }
            }
            Step::LetGo(k) => {
                stage.let_go(*k);
                h.quiet();
            }
            Step::Update => {
                h.update();
            }
        }
        h.menu_checks(&format!("step {n} ({step:?})"));
    }
    // Everything settles: whatever is open is one menu at most, and every
    // surface goes once its scene lets go.
    h.update();
    h.update();
    stage.let_go(usize::MAX);
    h.quiet();
    h.menu_checks("the end");
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: cases(),
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    /// No sequence of menu openings, closings, picks, keys, the switcher,
    /// the overview, refused grabs and windows going makes metator grab on
    /// anything but the frame while its menu holds the grab.
    #[test]
    fn no_sequence_makes_a_popup_grab_beside_the_open_one(steps in prop::collection::vec(step(), 1..40)) {
        run(&steps);
    }
}
