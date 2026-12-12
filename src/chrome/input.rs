//! The seat on metator's own connection: limen sends plain `wl_pointer` and
//! `wl_keyboard` events for the window manager's surfaces (frames, menus,
//! the switcher, the overview) to the window manager's client, like to any
//! other client. metator hands them to the scenes and acts on some itself:
//!
//! - **Moves and resizes from a frame are pointer operations of limen's**,
//!   as for a window's own request: limen takes the pointer from the frame
//!   (the frame gets `leave`, and its scene hears the buttons go up then),
//!   ends the implicit grab of the press, and measures the motion from the
//!   press (`pointer_op_started`), so the point grabbed stays under the
//!   pointer exactly although the operation starts a few pixels later.
//! - **A move from the title bar starts only once the pointer moves** (4
//!   px with the button held): a double click (maximize) must reach the
//!   frame as two clicks.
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
use super::overview;
use super::stage::Pointer;
use crate::conn::Wm;
use crate::geom::PointF;
use crate::model::{SeatId, WindowId};

/// How far the pointer moves with the button held before a press on the
/// title bar becomes a move.
pub const DRAG_THRESHOLD: f64 = 4.0;
const BTN_LEFT: u32 = 0x110;
const BTN_MIDDLE: u32 = 0x112;

/// Which of metator's surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Frame(WindowId),
    Menu,
    Switcher,
    Overview,
    Backdrop,
    Hint,
    /// A plugin's keyboard mode (`keymode.rs`).
    Keymode,
    /// The overview's overlay on an output (`zoomed.rs`).
    Zoom(crate::model::OutputId),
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
    keyboard_on: Option<Owner>,
    mods: u32,
    /// The serial of the latest button press on metator's surfaces (a
    /// popup's grab names it).
    press_serial: u32,
    /// The latest press on a frame: its window, where on the frame, its
    /// serial. A frame asks for its window menu on its scene's own time,
    /// after the press: by then the pointer may be elsewhere (on the menu a
    /// press before opened, off the frame), and the menu is the press's.
    frame_press: Option<(WindowId, (f64, f64), u32)>,
    /// The source of this pointer frame's scrolling (`axis_source`): a
    /// wheel's notches are counted, fingers' pixels added up.
    axis_source: Option<wl_pointer::AxisSource>,
    /// Scrolling of this pointer frame (across, down), in pixels and in
    /// notches.
    axis: (f64, f64),
    axis_discrete: (i32, i32),
}

impl Input {
    pub fn new(globals: &GlobalList, qh: &QueueHandle<Wm>, active: bool) -> Input {
        let seat = active
            .then(|| globals.bind::<WlSeat, _, _>(qh, 1..=7, ()).ok())
            .flatten();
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
            keyboard_on: None,
            mods: 0,
            press_serial: 0,
            frame_press: None,
            axis_source: None,
            axis: (0.0, 0.0),
            axis_discrete: (0, 0),
        }
    }

    pub fn wl_seat(&self) -> Option<WlSeat> {
        self.seat.clone()
    }

    /// Whether metator has a keyboard: one that says when it enters
    /// metator's surfaces.
    pub fn has_keyboard(&self) -> bool {
        self.keyboard.is_some()
    }

    pub fn press_serial(&self) -> u32 {
        self.press_serial
    }

    /// Where the latest press on this window's frame was, and its serial.
    pub fn frame_press(&self, id: WindowId) -> Option<((f64, f64), u32)> {
        self.frame_press.filter(|p| p.0 == id).map(|p| (p.1, p.2))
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

    /// Where the left button went down on a window's frame (surface
    /// coordinates).
    pub fn press_on(&self, id: WindowId) -> Option<(f64, f64)> {
        self.press.filter(|p| p.0 == id).map(|(_, x, y)| (x, y))
    }

    pub fn button_held_on_frame(&self, id: WindowId) -> bool {
        !self.held.is_empty() && self.pointer_on == Some(Owner::Frame(id))
    }

    pub fn grab_started(&mut self) {
        self.move_armed = None;
    }

    /// Where the pointer is on a window's frame, if it is there.
    /// Which of metator's surfaces has the keyboard.
    pub fn keyboard_on(&self) -> Option<Owner> {
        self.keyboard_on
    }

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
        if self.frame_press.is_some_and(|p| p.0 == id) {
            self.frame_press = None;
        }
        if self.move_armed == Some(id) {
            self.move_armed = None;
        }
    }

    fn add_discrete(&mut self, axis: WEnum<wl_pointer::Axis>, steps: i32) {
        match axis {
            WEnum::Value(wl_pointer::Axis::HorizontalScroll) => self.axis_discrete.0 += steps,
            WEnum::Value(wl_pointer::Axis::VerticalScroll) => self.axis_discrete.1 += steps,
            _ => {}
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
}

use wayland_client::Proxy;

impl Wm {
    fn model_seat(&self) -> Option<SeatId> {
        self.mirror.seats.keys().next().map(|s| SeatId(s.0))
    }

    fn send_to_stage(&mut self, owner: Option<Owner>, event: Pointer) {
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
            Some(Owner::Zoom(output)) => self.zoom_pointer_moved(output, at),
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
                    let o = match button {
                        BTN_MIDDLE => self.chrome.overview.close_at(p),
                        BTN_LEFT => self.chrome.overview.press(p),
                        _ => overview::Outcome::None,
                    };
                    self.overview_outcome(o);
                }
            }
            Some(Owner::Zoom(output)) if button == BTN_LEFT => self.zoom_pressed(output, at),
            _ => {}
        }
    }

    fn pointer_released(&mut self) {
        self.chrome.input.move_armed = None;
        self.chrome.input.press = None;
        if let Some(Owner::Zoom(output)) = self.chrome.input.pointer_on {
            let at = self.chrome.input.at;
            self.zoom_released(output, at);
        }
        if self.chrome.input.pointer_on == Some(Owner::Overview)
            && let Some(p) = self.global(self.chrome.input.at)
        {
            let o = self.chrome.overview.release(p);
            self.overview_outcome(o);
        }
    }

    /// A key pressed on one of metator's surfaces: the key it is, if one
    /// they act on, and the text it makes, if any.
    fn key_pressed(&mut self, key: Option<Key>, text: Option<String>) {
        match (self.chrome.input.keyboard_on, key) {
            (Some(Owner::Menu), Some(key)) => self.menu_key(key),
            (Some(Owner::Switcher), Some(key)) => {
                let shift = self.chrome.input.mods & mask::SHIFT != 0;
                let o = self.chrome.switcher.key(key, shift);
                self.switcher_outcome(o);
            }
            (Some(Owner::Zoom(_)), key) => self.zoom_key(key, text),
            (Some(Owner::Overview), key) => {
                let o = match (key, text) {
                    (Some(key), _) if self.chrome.overview.takes(key) => self.chrome.overview.key(key),
                    (_, Some(text)) => self.chrome.overview.text(&text),
                    (Some(key), None) => self.chrome.overview.key(key),
                    (None, None) => overview::Outcome::None,
                };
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
                wm.send_to_stage(owner, Pointer::Enter(surface_x, surface_y));
                wm.pointer_moved();
            }
            wl_pointer::Event::Leave { .. } => {
                let owner = wm.chrome.input.pointer_on.take();
                // Left with a button down (a pointer operation took the
                // pointer): the scene hears the buttons go up.
                wm.chrome.input.move_armed = None;
                for button in std::mem::take(&mut wm.chrome.input.held) {
                    wm.send_to_stage(owner, Pointer::Button(button, false));
                }
                wm.send_to_stage(owner, Pointer::Leave);
                if owner == Some(Owner::Menu) {
                    wm.menu_select(None);
                }
            }
            wl_pointer::Event::Motion {
                surface_x, surface_y, ..
            } => {
                wm.chrome.input.at = (surface_x, surface_y);
                let owner = wm.chrome.input.pointer_on;
                wm.send_to_stage(owner, Pointer::Motion(surface_x, surface_y));
                wm.pointer_moved();
            }
            wl_pointer::Event::Button {
                serial, button, state, ..
            } => {
                let pressed = state == WEnum::Value(wl_pointer::ButtonState::Pressed);
                let owner = wm.chrome.input.pointer_on;
                if pressed {
                    wm.chrome.input.press_serial = serial;
                    if let Some(Owner::Frame(id)) = owner {
                        wm.chrome.input.frame_press = Some((id, wm.chrome.input.at, serial));
                    }
                    if !wm.chrome.input.held.contains(&button) {
                        wm.chrome.input.held.push(button);
                    }
                    wm.send_to_stage(owner, Pointer::Button(button, true));
                    wm.pointer_pressed(button);
                } else {
                    wm.chrome.input.held.retain(|b| *b != button);
                    wm.send_to_stage(owner, Pointer::Button(button, false));
                    if button == BTN_LEFT || wm.chrome.input.held.is_empty() {
                        wm.pointer_released();
                    }
                }
            }
            wl_pointer::Event::AxisValue120 { axis, value120 } => {
                let owner = wm.chrome.input.pointer_on;
                wm.send_to_stage(owner, Pointer::Wheel(-value120 as f32 / 120.0));
                // Whole notches only (a high-resolution wheel's parts add up).
                wm.chrome
                    .input
                    .add_discrete(axis, value120.signum() * i32::from(value120.abs() >= 60));
            }
            wl_pointer::Event::AxisDiscrete { axis, discrete } => {
                let owner = wm.chrome.input.pointer_on;
                wm.send_to_stage(owner, Pointer::Wheel(-discrete as f32));
                wm.chrome.input.add_discrete(axis, discrete);
            }
            // The overview's own scrolling: workspaces up and down, windows
            // along the row (`zoom.rs`), by a frame's sum.
            wl_pointer::Event::AxisSource {
                axis_source: WEnum::Value(source),
            } => wm.chrome.input.axis_source = Some(source),
            wl_pointer::Event::Axis { axis, value, .. } => {
                let input = &mut wm.chrome.input;
                match axis {
                    WEnum::Value(wl_pointer::Axis::HorizontalScroll) => input.axis.0 += value,
                    WEnum::Value(wl_pointer::Axis::VerticalScroll) => input.axis.1 += value,
                    _ => {}
                }
            }
            wl_pointer::Event::AxisStop { .. } => {
                if let Some(Owner::Zoom(_)) = wm.chrome.input.pointer_on {
                    wm.zoom_scroll_stop();
                }
            }
            wl_pointer::Event::Frame => {
                let input = &mut wm.chrome.input;
                let source = input.axis_source.take();
                let axis = std::mem::take(&mut input.axis);
                let discrete = std::mem::take(&mut input.axis_discrete);
                if let Some(Owner::Zoom(output)) = input.pointer_on {
                    let wheel = matches!(
                        source,
                        Some(wl_pointer::AxisSource::Wheel | wl_pointer::AxisSource::WheelTilt)
                    ) || discrete != (0, 0);
                    if wheel {
                        if discrete != (0, 0) {
                            wm.zoom_scrolled(output, f64::from(discrete.0), f64::from(discrete.1), true);
                        } else if axis != (0.0, 0.0) {
                            // A wheel whose notches were not told: its
                            // direction, once.
                            wm.zoom_scrolled(output, axis.0.signum(), axis.1.signum(), true);
                        }
                    } else if axis != (0.0, 0.0) {
                        wm.zoom_scrolled(output, axis.0, axis.1, false);
                    }
                }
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
                wm.chrome_keyboard_entered(owner);
                if let Some((scene, sheet)) = owner.and_then(|o| wm.scene_of(o))
                    && let Some(stage) = wm.stage_mut()
                {
                    stage.keyboard_focus(scene, sheet, true);
                }
            }
            wl_keyboard::Event::Leave { surface, .. } => {
                let owner = wm.chrome.input.keyboard_on.take();
                if let Some((scene, sheet)) = owner.and_then(|o| wm.scene_of(o))
                    && let Some(stage) = wm.stage_mut()
                {
                    stage.keyboard_focus(scene, sheet, false);
                }
                // A Shift held as the keyboard left is not held in scaena's
                // keys when it comes back.
                if let Some(stage) = wm.stage_mut() {
                    stage.keyboard_left();
                }
                // Without the keyboard the switcher would never see its
                // modifiers released: it closes, choosing nothing; the
                // overview leaves. Only for the surface open now: the leave
                // of one that closed may come after a new one opened.
                match wm.owner_of(&surface) {
                    Some(Owner::Switcher) => wm.chrome_switcher_lost_keyboard(),
                    Some(Owner::Overview) => wm.chrome_overview_lost_keyboard(),
                    Some(Owner::Zoom(_)) => wm.zoom_lost_keyboard(),
                    Some(Owner::Keymode) => wm.keymode_left(),
                    _ => {}
                }
            }
            // scaena makes the keys: keysyms and composed text (dead keys,
            // Compose) from the compositor's keymap and modifiers.
            wl_keyboard::Event::Keymap { format, fd, size } => {
                if format == WEnum::Value(wl_keyboard::KeymapFormat::XkbV1)
                    && let Some(stage) = wm.stage_mut()
                {
                    stage.keymap(fd, size);
                }
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                // A held binding repeats as keys do (`bindings`).
                wm.bindings.set_repeat_info(rate, delay);
                if let Some(stage) = wm.stage_mut() {
                    stage.repeat_info(rate, delay);
                }
            }
            wl_keyboard::Event::Key { key, state, .. } => {
                let pressed = state == WEnum::Value(wl_keyboard::KeyState::Pressed);
                // Every key goes to the scene with the keyboard (and is
                // made once: composing has state); metator acts on the
                // keys it knows by their codes, the same on every layout,
                // and on the text typed.
                let to = wm.chrome.input.keyboard_on.and_then(|o| wm.scene_of(o));
                let typed = match wm.stage_mut() {
                    Some(stage) => stage.key(to, key, pressed),
                    None => return,
                };
                // A plugin's keyboard mode takes every key by what it is
                // (`keymode.rs`), the text it types never.
                if wm.chrome.input.keyboard_on == Some(Owner::Keymode) {
                    if pressed {
                        let mods = wm.chrome.input.mods;
                        wm.keymode_key(typed.base, typed.keysym, mods);
                    }
                    return;
                }
                let k = Key::from_code(key);
                if pressed && (k.is_some() || typed.text.is_some()) {
                    wm.key_pressed(k, typed.text);
                }
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                if let Some(stage) = wm.stage_mut() {
                    stage.modifiers(mods_depressed, mods_latched, mods_locked, group);
                }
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
