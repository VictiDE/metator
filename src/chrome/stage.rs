//! What metator needs from a scene runtime, as a trait: [`Stage`].
//!
//! The real one is scaena embedded as a library ([`super::scaena`]); the
//! fake-compositor tests use one that draws nothing and commits the
//! surfaces itself. Each started scene is one instance of one scene file
//! shown on one or more of metator's surfaces ("sheets", in the order they
//! were given).

use std::os::fd::{BorrowedFd, OwnedFd};
use std::time::Duration;

use wayland_client::protocol::wl_surface::WlSurface;

/// A running scene, named by the stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SceneId(pub u64);

/// Which scene file (under victi-shell's `wm/`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Frame,
    Menu,
    Switcher,
    Overview,
    /// The overview of every workspace (`zoomed.rs`): its backdrop, tiles
    /// and overlay.
    Zoom,
    Hint,
    /// A plugin's keyboard mode: one transparent pixel holding the
    /// keyboard (`keymode.rs`).
    Keymode,
}

impl Kind {
    /// Its short name (as `METATOR_TEST_BREAK` names it).
    pub fn name(self) -> &'static str {
        match self {
            Kind::Frame => "frame",
            Kind::Menu => "menu",
            Kind::Switcher => "switcher",
            Kind::Overview => "overview",
            Kind::Zoom => "zoom",
            Kind::Hint => "hint",
            Kind::Keymode => "keymode",
        }
    }

    /// The scene's path relative to the scene root (victi-shell).
    pub fn path(self) -> &'static str {
        match self {
            Kind::Frame => "wm/frame/frame.scn",
            Kind::Menu => "wm/menu/menu.scn",
            Kind::Switcher => "wm/switcher/switcher.scn",
            Kind::Overview => "wm/overview/overview.scn",
            Kind::Zoom => "wm/zoom/zoom.scn",
            Kind::Hint => "wm/hint/hint.scn",
            Kind::Keymode => "wm/keymode/keymode.scn",
        }
    }
}

/// A fact or a live text, as `scaena --say` writes it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Value {
    Fact(String, String),
    Text(String, String),
}

impl Value {
    pub fn fact(name: impl Into<String>, value: impl ToString) -> Value {
        Value::Fact(name.into(), value.to_string())
    }

    pub fn text(name: impl Into<String>, text: impl Into<String>) -> Value {
        Value::Text(name.into(), text.into())
    }

    pub fn name(&self) -> &str {
        match self {
            Value::Fact(n, _) | Value::Text(n, _) => n,
        }
    }
}

/// One surface to show a scene on.
pub struct View {
    pub surface: WlSurface,
    /// Which of the scene's `surface` declarations it shows (0 unless the
    /// scene declares several).
    pub index: usize,
    pub size: (u32, u32),
    pub scale: f64,
}

/// Pointer input on one sheet, surface-local.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pointer {
    Enter(f64, f64),
    Motion(f64, f64),
    Leave,
    /// A Linux button code, pressed or released.
    Button(u32, bool),
    /// Wheel notches, positive is up.
    Wheel(f32),
}

/// What a key did, as the stage made it from the seat's keymap: the text it
/// typed, composed (a dead key and the letter after it make one letter), if
/// any.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Typed {
    /// `None` for a key that types nothing (an arrow, a modifier, a
    /// release) and for a dead key waiting for the next one.
    pub text: Option<String>,
    /// A dead key or a Compose sequence has begun and waits for more keys.
    pub composing: bool,
    /// The keysym it makes now (`xkb_state_key_get_one_sym`).
    pub keysym: u32,
    /// The keysym on its first level in the keymap's first layout: the key
    /// it is, whatever layout is active (what a plugin's keyboard mode
    /// matches, as bindings do).
    pub base: u32,
}

/// What a scene's window is to assistive technologies (AT-SPI).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// A window (AT-SPI's `frame`): a window's frame, the overview.
    Window,
    /// A dialog (`dialog`): the switcher, the window menu.
    Dialog,
}

/// What a scene asks of the window manager.
#[derive(Debug, Clone, PartialEq)]
pub enum StageEvent {
    Close,
    Maximize,
    Minimize,
    Fullscreen,
    /// A press on the title bar: a move, once the pointer moves.
    Move,
    /// A press on a resize edge (`limen_window_v1.edges` bits).
    Resize(u32),
    Menu,
    /// Any other event the scene emits.
    Emitted(String, Option<f32>),
    /// The cursor the scene wants over a sheet (a CSS / xcursor name and the
    /// `wp_cursor_shape_device_v1` shape).
    Cursor(&'static str, u32),
    /// A redraw at a new size reached the compositor (also when nobody
    /// waits for it any more).
    Committed,
    /// The scene stopped (its render failed, or the connection is gone).
    Lost(String),
}

/// How a redraw at a new size went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Committed {
    /// Committed with the `before_commit` closure run before it.
    Synced,
    /// Nothing to commit (same size): the closure did not run.
    Unchanged,
    /// Not in time; the closure did not run and never will.
    TimedOut,
    /// The closure ran but the present was late; the surface was committed
    /// without a buffer, so the update may finish.
    Late,
    /// Another change or a detach came first; the closure did not run.
    Dropped,
}

/// A redraw in flight.
pub trait Ticket: Send {
    /// Waits for it at most `timeout`. Whatever it says, finishing the
    /// update afterwards is safe.
    fn wait(&mut self, timeout: Duration) -> Committed;

    /// How it went, if it is over (without waiting or taking it back).
    fn poll(&mut self) -> Option<Committed>;
}

/// Runs code right before the surface's commit, on the thread that
/// commits (`limen_decoration_v1.sync_next_commit`).
pub type BeforeCommit = Box<dyn FnOnce() + Send + 'static>;

/// A scene runtime on metator's connection.
pub trait Stage {
    /// Starts a scene on these surfaces with these values set from the first
    /// frame on.
    fn start(&mut self, kind: Kind, views: Vec<View>, values: &[Value]) -> Result<SceneId, String>;

    /// Changes facts and texts (in one frame).
    fn set(&mut self, id: SceneId, values: &[Value]);

    /// Redraws one sheet at a new size with these values, and runs
    /// `before_commit` right before that frame's commit.
    fn resize(
        &mut self,
        id: SceneId,
        sheet: usize,
        size: (u32, u32),
        scale: f64,
        values: &[Value],
        before_commit: Option<BeforeCommit>,
    ) -> Box<dyn Ticket>;

    fn pointer(&mut self, id: SceneId, sheet: usize, event: Pointer);

    /// The seat's keymap (`wl_keyboard.keymap`, `xkb_v1`): what keys are
    /// turned into text with.
    fn keymap(&mut self, fd: OwnedFd, size: u32) {
        let _ = (fd, size);
    }

    /// `wl_keyboard.modifiers`, as it came.
    fn modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        let _ = (depressed, latched, locked, group);
    }

    /// `wl_keyboard.repeat_info`: the scenes repeat a key held on them so.
    fn repeat_info(&mut self, rate: i32, delay: i32) {
        let _ = (rate, delay);
    }

    /// `wl_keyboard.leave`, as it came: the modifiers held are let go until
    /// the compositor says them again after the next enter (scaena's
    /// `Host::keyboard_left`).
    fn keyboard_left(&mut self) {}

    /// A key of the seat (its Linux code), pressed or released: given to
    /// the scene and sheet that have the keyboard, if any, and what it typed
    /// with the keymap and modifiers said (composing dead keys and Compose)
    /// returned.
    fn key(&mut self, to: Option<(SceneId, usize)>, code: u32, pressed: bool) -> Typed;

    fn keyboard_focus(&mut self, id: SceneId, sheet: usize, focused: bool);

    /// Tells assistive technologies of the scene: a window of metator's on
    /// AT-SPI, with this name and role, holding the scene's zones; on the
    /// bus only while one listens.
    fn expose(&mut self, id: SceneId, name: &str, role: Role) {
        let _ = (id, name, role);
    }

    /// A new name for an exposed scene's window ("frame of <new title>").
    fn set_accessible_name(&mut self, id: SceneId, name: &str) {
        let _ = (id, name);
    }

    /// Where an exposed scene's main sheet is on the screen (logical
    /// pixels), so assistive technologies get screen positions too.
    fn set_screen_position(&mut self, id: SceneId, at: Option<(i32, i32)>) {
        let _ = (id, at);
    }

    /// Where metator's own focus is in an exposed scene, for assistive
    /// technologies: the zone of that name (the switcher's selected row,
    /// the overview's selected window, the menu's selected row), or `None`
    /// for the scene's own. metator keeps that focus itself (it decides
    /// what a released Alt, Return or a click picks); the scene only draws
    /// it, so without this a screen reader would not hear it move.
    fn set_focus(&mut self, id: SceneId, zone: Option<&str>) {
        let _ = (id, zone);
    }

    /// Fires an event of the scene.
    fn emit(&mut self, id: SceneId, event: &str, value: Option<f32>);

    /// Stops the scene. It may hold on to its surfaces a while longer (a
    /// render thread letting go of them on its own time): `then` runs once
    /// it has, on any thread, and is where the caller destroys them. Never
    /// waits for the scene: metator calls it inside updates.
    fn stop(&mut self, id: SceneId, then: Box<dyn FnOnce() + Send>);

    /// The size (logical pixels) of the last picture of a sheet handed to
    /// the compositor, if one was.
    fn presented(&self, id: SceneId, sheet: usize) -> Option<(u32, u32)>;

    /// What the scenes asked for since the last call.
    fn drain(&mut self) -> Vec<(SceneId, StageEvent)>;

    /// Readable while [`Stage::drain`] has something.
    fn fd(&self) -> Option<BorrowedFd<'_>>;

    /// Another descriptor that is readable while [`Stage::drain`] has
    /// something (a stage whose own threads report besides the runtime's
    /// queue).
    fn wake_fd(&self) -> Option<BorrowedFd<'_>> {
        None
    }

    /// One of a scene's own `let`s that is a number, as the scene starts
    /// (its facts' first values): a size metator needs before it starts the
    /// scene (`sizes.rs`). `None` if the scene has no such `let` (or cannot
    /// be read).
    fn let_value(&mut self, kind: Kind, name: &str) -> Option<f64> {
        let _ = (kind, name);
        None
    }

    /// Whether a scene declares a fact or text of this name: what a newer
    /// scene can show (a tabbed column's tabs, the overview's filter) is
    /// only sent to scenes that have it.
    fn declares(&mut self, kind: Kind, name: &str) -> bool {
        let _ = (kind, name);
        false
    }

    /// The applied look's style (`None`: the installed scenes), for the
    /// scenes started from now on ([`super::look`]). Whether they change:
    /// then metator reads their sizes again and starts every part again.
    fn restyle(&mut self, style: Option<&super::look::Style>) -> bool {
        let _ = style;
        false
    }
}
