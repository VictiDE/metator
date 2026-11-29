//! The seat on metator's own connection: limen sends plain `wl_pointer` and
//! `wl_keyboard` events for the window manager's surfaces (frames, menus,
//! the switcher, the overview) to the window manager's client, like to any
//! other client. metator hands them to the scenes and acts on some itself:
//!
//! - **A move from the title bar starts only once the pointer moves** (4
//!   px with the button held). The frame scene says `wm_move` on the press;
//!   starting the pointer operation right away would take the pointer away
//!   from the frame, and a double click (maximize) would never reach it.
//! - **A release before the pointer operation started** (a quick drag)
//!   ends the grab, since limen's operation would never see a release.
//! - The menu, the switcher and the overview are hit tested here, with the
//!   same layout their scenes draw from.
//! - Cursor shapes go through `wp_cursor_shape_manager_v1` when the
//!   compositor offers it on this socket (limen does not yet: the cursor
//!   then stays whatever the compositor shows).

use wayland_client::globals::GlobalList;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_keyboard::{self, WlKeyboard};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{self, WpCursorShapeDeviceV1};
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_manager_v1::WpCursorShapeManagerV1;

use super::keys::{Key, mask};
use super::stage::{Mods, Pointer};
use crate::conn::{Pending, Wm};
use crate::geom::PointF;
use crate::model::{Input as ModelInput, Request, SeatId, WindowId};

/// How far the pointer moves with the button held before a press on the
/// title bar becomes a move.
pub const DRAG_THRESHOLD: f64 = 4.0;
const BTN_LEFT: u32 = 0x110;

/// Which of metator's surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Frame(WindowId),
    Menu,
    Switcher,
    Overview,
    Backdrop,
    Hint,
}

/// The pointer and keyboard as far as metator's surfaces see them.
pub struct Input {
    seat: Option<WlSeat>,
    pointer: Option<WlPointer>,
    keyboard: Option<WlKeyboard>,
    cursor_manager: Option<WpCursorShapeManagerV1>,
    cursor: Option<WpCursorShapeDeviceV1>,
    cursor_said: bool,
    enter_serial: u32,
    pointer_on: Option<Owner>,
    at: (f64, f64),
    held: Vec<u32>,
    /// Where the left button went down on a frame.
    press: Option<(WindowId, f64, f64)>,
    /// The frame said `wm_move` for this press.
    move_armed: Option<WindowId>,
    /// A grab started from a frame, until the pointer operation has it.
    grab: Option<WindowId>,
    keyboard_on: Option<Owner>,
    mods: u32,
}

impl Input {
    pub fn new(globals: &GlobalList, qh: &QueueHandle<Wm>, active: bool) -> Input {
        let seat = active.then(|| globals.bind::<WlSeat, _, _>(qh, 1..=7, ()).ok()).flatten();
        if active && seat.is_none() {
            tracing::warn!("chrome: no wl_seat on this connection; frames get no pointer input");
        }
        let cursor_manager = active
            .then(|| globals.bind::<WpCursorShapeManagerV1, _, _>(qh, 1..=1, ()).ok())
            .flatten();
        if active && cursor_manager.is_none() {
            tracing::info!(
                "chrome: no wp_cursor_shape_manager_v1 on the window manager's socket; frames cannot set the cursor"
            );
        }
        Input {
            seat,
            pointer: None,
            keyboard: None,
            cursor_manager,
            cursor: None,
            cursor_said: false,
            enter_serial: 0,
            pointer_on: None,
            at: (0.0, 0.0),
            held: Vec::new(),
            press: None,
            move_armed: None,
            grab: None,
            keyboard_on: None,
            mods: 0,
        }
    }

    pub fn set_cursor(&mut self, name: &str, shape: u32) {
        match (&self.cursor, wp_cursor_shape_device_v1::Shape::try_from(shape)) {
            (Some(device), Ok(shape)) => device.set_shape(self.enter_serial, shape),
            _ if !self.cursor_said => {
                tracing::debug!("chrome: cursor {name} not set: no cursor-shape global");
                self.cursor_said = true;
            }
            _ => {}
        }
    }

    /// The frame said `wm_move`. True when the pointer has already moved
    /// far enough with the button held (start now); otherwise the move
    /// starts with the motion that crosses the threshold.
    pub fn arm_move(&mut self, id: WindowId) -> bool {
        let Some((on, x, y)) = self.press.filter(|(on, _, _)| *on == id) else {
            return false;
        };
        if !self.held.contains(&BTN_LEFT) || self.pointer_on != Some(Owner::Frame(on)) {
            return false;
        }
        if (self.at.0 - x).hypot(self.at.1 - y) >= DRAG_THRESHOLD {
            self.move_armed = None;
            return true;
        }
        self.move_armed = Some(id);
        false
    }

    /// How far the pointer has moved since the press on a frame (zero
    /// without one); frames are drawn unscaled outside the overview.
    pub fn lead(&self) -> crate::geom::PointF {
        match self.press {
            Some((_, x, y)) => crate::geom::PointF::new(self.at.0 - x, self.at.1 - y),
            None => crate::geom::PointF::default(),
        }
    }

    pub fn button_held_on_frame(&self, id: WindowId) -> bool {
        !self.held.is_empty() && self.pointer_on == Some(Owner::Frame(id))
    }

    pub fn grab_started(&mut self, id: WindowId) {
        self.grab = Some(id);
        self.move_armed = None;
    }

    /// Where the pointer is on a window's frame, if it is there.
    pub fn pointer_on_frame(&self, id: WindowId) -> Option<(f64, f64)> {
        (self.pointer_on == Some(Owner::Frame(id))).then_some(self.at)
    }

    pub fn forget_frame(&mut self, id: WindowId) {
        if self.pointer_on == Some(Owner::Frame(id)) {
            self.pointer_on = None;
        }
        if self.press.is_some_and(|p| p.0 == id) {
            self.press = None;
        }
        if self.move_armed == Some(id) {
            self.move_armed = None;
        }
        if self.grab == Some(id) {
            self.grab = None;
        }
    }

    pub fn teardown(&mut self) {
        if let Some(c) = self.cursor.take() {
            c.destroy();
        }
        if let Some(m) = self.cursor_manager.take() {
            m.destroy();
        }
        if let Some(p) = self.pointer.take()
            && p.version() >= 3
        {
            p.release();
        }
        if let Some(k) = self.keyboard.take()
            && k.version() >= 3
        {
            k.release();
        }
        if let Some(s) = self.seat.take()
            && s.version() >= 5
        {
            s.release();
        }
    }

    fn mods(&self) -> Mods {
        Mods {
            ctrl: self.mods & mask::CTRL != 0,
            alt: self.mods & mask::ALT != 0,
            shift: self.mods & mask::SHIFT != 0,
            logo: self.mods & mask::LOGO != 0,
        }
    }
}

use wayland_client::Proxy;

impl Wm {
    fn model_seat(&self) -> Option<SeatId> {
        self.mirror.seats.keys().next().map(|s| SeatId(s.0))
    }

    fn to_stage(&mut self, owner: Option<Owner>, event: Pointer) {
        let Some((scene, sheet)) = owner.and_then(|o| self.scene_of(o)) else {
            return;
        };
        if let Some(stage) = self.stage_mut() {
            stage.pointer(scene, sheet, event);
        }
    }

    fn global(&self, local: (f64, f64)) -> Option<PointF> {
        let o = self.overview_origin()?;
        Some(PointF::new(f64::from(o.x) + local.0, f64::from(o.y) + local.1))
    }

    fn pointer_moved(&mut self) {
        let at = self.chrome.input.at;
        match self.chrome.input.pointer_on {
            Some(Owner::Frame(id)) => {
                if self.chrome.input.move_armed == Some(id)
                    && self.chrome.input.held.contains(&BTN_LEFT)
                    && let Some((_, x, y)) = self.chrome.input.press
                    && (at.0 - x).hypot(at.1 - y) >= DRAG_THRESHOLD
                    && let Some(seat) = self.model_seat()
                {
                    self.chrome.input.move_armed = None;
                    self.start_frame_grab(id, seat, None);
                }
            }
            Some(Owner::Menu) => {
                let row = self.menu_row_at(at.0, at.1);
                self.menu_select(row);
            }
            Some(Owner::Switcher) => {
                if let Some(row) = self.switcher_row_at(at.0, at.1) {
                    let o = self.chrome.switcher.hover(row);
                    self.switcher_outcome(o);
                }
            }
            Some(Owner::Overview) => {
                if let Some(p) = self.global(at) {
                    let o = self.chrome.overview.pointer(p);
                    self.overview_outcome(o);
                }
            }
            _ => {}
        }
    }

    fn pointer_pressed(&mut self, button: u32) {
        let at = self.chrome.input.at;
        let on = self.chrome.input.pointer_on;
        self.chrome_press_elsewhere(on);
        match on {
            Some(Owner::Frame(id)) if button == BTN_LEFT => self.chrome.input.press = Some((id, at.0, at.1)),
            Some(Owner::Menu) => {
                if let Some(row) = self.menu_row_at(at.0, at.1) {
                    self.menu_pick(row);
                }
            }
            Some(Owner::Switcher) => {
                if let Some(row) = self.switcher_row_at(at.0, at.1) {
                    let o = self.chrome.switcher.pick(row);
                    self.switcher_outcome(o);
                }
            }
            Some(Owner::Overview) => {
                if let Some(p) = self.global(at) {
                    let o = self.chrome.overview.press(p);
                    self.overview_outcome(o);
                }
            }
            _ => {}
        }
    }

    fn pointer_released(&mut self) {
        self.chrome.input.move_armed = None;
        self.chrome.input.press = None;
        let Some(id) = self.chrome.input.grab.take() else {
            return;
        };
        // Still queued: the grab never started, so it never starts.
        let queued = self.pending.iter().position(|p| {
            matches!(p, Pending::Input(ModelInput::Request { id: w, request: Request::Move { .. } | Request::Resize { .. } }) if *w == id)
                || matches!(p, Pending::Input(ModelInput::FrameMove { id: w, .. }) if *w == id)
        });
        match queued {
            Some(i) => {
                self.pending.remove(i);
            }
            None => {
                // Started, but limen's operation may have begun after the
                // release: end it, as a binding's release would.
                if let Some(seat) = self.model_seat() {
                    self.pending.push(Pending::Input(ModelInput::PointerBindingReleased { seat }));
                    self.manager.update_dirty();
                }
            }
        }
    }

    fn key_pressed(&mut self, key: Key) {
        match self.chrome.input.keyboard_on {
            Some(Owner::Menu) => self.menu_key(key),
            Some(Owner::Switcher) => {
                let shift = self.chrome.input.mods & mask::SHIFT != 0;
                let o = self.chrome.switcher.key(key, shift);
                self.switcher_outcome(o);
            }
            Some(Owner::Overview) => {
                let o = self.chrome.overview.key(key);
                self.overview_outcome(o);
            }
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, ()> for Wm {
    fn event(wm: &mut Self, seat: &WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(c),
        } = event
        {
            let input = &mut wm.chrome.input;
            if c.contains(wl_seat::Capability::Pointer) && input.pointer.is_none() {
                let pointer = seat.get_pointer(qh, ());
                if let Some(m) = &input.cursor_manager {
                    input.cursor = Some(m.get_pointer(&pointer, qh, ()));
                }
                input.pointer = Some(pointer);
            }
            if c.contains(wl_seat::Capability::Keyboard) && input.keyboard.is_none() {
                input.keyboard = Some(seat.get_keyboard(qh, ()));
            }
        }
    }
}

impl Dispatch<WlPointer, ()> for Wm {
    fn event(wm: &mut Self, _: &WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface,
                surface_x,
                surface_y,
            } => {
                let owner = wm.owner_of(&surface);
                let input = &mut wm.chrome.input;
                input.enter_serial = serial;
                input.pointer_on = owner;
                input.at = (surface_x, surface_y);
                wm.to_stage(owner, Pointer::Enter(surface_x, surface_y));
                wm.pointer_moved();
            }
            wl_pointer::Event::Leave { .. } => {
                let owner = wm.chrome.input.pointer_on.take();
                // The pointer operation took the pointer (or it left): the
                // grab is limen's now.
                wm.chrome.input.move_armed = None;
                wm.chrome.input.grab = None;
                wm.chrome.input.held.clear();
                wm.to_stage(owner, Pointer::Leave);
                if owner == Some(Owner::Menu) {
                    wm.menu_select(None);
                }
            }
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                wm.chrome.input.at = (surface_x, surface_y);
                let owner = wm.chrome.input.pointer_on;
                wm.to_stage(owner, Pointer::Motion(surface_x, surface_y));
                wm.pointer_moved();
            }
            wl_pointer::Event::Button { button, state, .. } => {
                let pressed = state == WEnum::Value(wl_pointer::ButtonState::Pressed);
                let owner = wm.chrome.input.pointer_on;
                if pressed {
                    if !wm.chrome.input.held.contains(&button) {
                        wm.chrome.input.held.push(button);
                    }
                    wm.to_stage(owner, Pointer::Button(button, true));
                    wm.pointer_pressed(button);
                } else {
                    wm.chrome.input.held.retain(|b| *b != button);
                    wm.to_stage(owner, Pointer::Button(button, false));
                    if button == BTN_LEFT || wm.chrome.input.held.is_empty() {
                        wm.pointer_released();
                    }
                }
            }
            wl_pointer::Event::AxisValue120 { value120, .. } => {
                let owner = wm.chrome.input.pointer_on;
                wm.to_stage(owner, Pointer::Wheel(-value120 as f32 / 120.0));
            }
            wl_pointer::Event::AxisDiscrete { discrete, .. } => {
                let owner = wm.chrome.input.pointer_on;
                wm.to_stage(owner, Pointer::Wheel(-discrete as f32));
            }
            _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, ()> for Wm {
    fn event(wm: &mut Self, _: &WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_keyboard::Event::Enter { surface, .. } => {
                let owner = wm.owner_of(&surface);
                wm.chrome.input.keyboard_on = owner;
                if let Some((scene, sheet)) = owner.and_then(|o| wm.scene_of(o))
                    && let Some(stage) = wm.stage_mut()
                {
                    stage.keyboard_focus(scene, sheet, true);
                }
            }
            wl_keyboard::Event::Leave { .. } => {
                if let Some((scene, sheet)) = wm.chrome.input.keyboard_on.take().and_then(|o| wm.scene_of(o))
                    && let Some(stage) = wm.stage_mut()
                {
                    stage.keyboard_focus(scene, sheet, false);
                }
            }
            wl_keyboard::Event::Key { key, state, .. } => {
                let pressed = state == WEnum::Value(wl_keyboard::KeyState::Pressed);
                let Some(k) = Key::from_code(key) else {
                    return;
                };
                let mods = wm.chrome.input.mods();
                if let Some((scene, _)) = wm.chrome.input.keyboard_on.and_then(|o| wm.scene_of(o))
                    && let Some(stage) = wm.stage_mut()
                {
                    stage.key(scene, k.keysym(), mods, key, pressed);
                }
                if pressed {
                    wm.key_pressed(k);
                }
            }
            wl_keyboard::Event::Modifiers { mods_depressed, .. } => {
                wm.chrome.input.mods = mods_depressed;
                if wm.chrome.switcher.is_open() {
                    let o = wm.chrome.switcher.modifiers(mods_depressed);
                    wm.switcher_outcome(o);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WpCursorShapeManagerV1, ()> for Wm {
    fn event(
        _: &mut Self,
        _: &WpCursorShapeManagerV1,
        _: <WpCursorShapeManagerV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpCursorShapeDeviceV1, ()> for Wm {
    fn event(
        _: &mut Self,
        _: &WpCursorShapeDeviceV1,
        _: <WpCursorShapeDeviceV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

wayland_client::delegate_noop!(Wm: ignore WlCompositor);
wayland_client::delegate_noop!(Wm: ignore WlSurface);
