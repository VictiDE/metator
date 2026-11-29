//! The fake compositor's xdg-shell, for the window menu: `xdg_wm_base`,
//! positioners, `xdg_surface`s and `xdg_popup`s whose parent is a window's
//! decoration (`limen_decoration_v1.get_popup`), with a seat's popup grab
//! as limen keeps it (smithay's `PopupManager::grab_popup` and limen's
//! `protocol/popup.rs`):
//!
//! - A grab is one chain of popups: a popup grabs on the topmost one, or on
//!   its toplevel (here a decoration) while no popup of the chain is open.
//!   Grabbing anywhere else while a popup of the chain is open (not
//!   destroyed, not dismissed) is `xdg_wm_base.not_the_topmost_popup`, the
//!   protocol error that ended metator's connection when a second right
//!   click opened a menu beside the first.
//! - Destroying a popup of the chain that is not its topmost is the same
//!   error; grabbing on a popup already mapped is `xdg_popup.invalid_grab`.
//! - A grab whose serial is not a press the client got, or while a layer
//!   surface holds the keyboard exclusively ([`Fake::refuse_grabs`]), is
//!   refused with `popup_done` at once.
//! - Acking a serial that was not sent, or after the role object is gone,
//!   is `xdg_wm_base.invalid_surface_state`; destroying an `xdg_surface`
//!   before its popup is `xdg_surface.defunct_role_object`.
//!
//! Errors are posted (the connection ends, as with limen) and recorded in
//! [`Fake::errors`]; [`Fake::popup_violations`] collects what limen
//! tolerates but a careful window manager does not do (a popup outliving
//! the decoration it belongs to).

use std::collections::BTreeMap;

use wayland_protocols::xdg::shell::server::{xdg_popup, xdg_positioner, xdg_surface, xdg_wm_base};
use wayland_server::protocol::wl_pointer::{self, WlPointer};
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};

use xdg_popup::XdgPopup;
use xdg_positioner::XdgPositioner;
use xdg_surface::XdgSurface;
use xdg_wm_base::XdgWmBase;

use super::fake::Fake;

/// One popup metator made.
#[derive(Debug)]
pub struct PopupState {
    pub resource: XdgPopup,
    pub xdg_surface: XdgSurface,
    /// The `wl_surface`'s protocol id.
    pub surface: u32,
    /// The window whose decoration is its parent, once `get_popup` said so.
    pub parent: Option<String>,
    pub grabbed: bool,
    /// It got `popup_done`.
    pub dismissed: bool,
    pub destroyed: bool,
    /// Its initial commit came (it was configured).
    pub committed: bool,
}

impl PopupState {
    /// Open: neither destroyed nor dismissed.
    pub fn open(&self) -> bool {
        !self.destroyed && !self.dismissed
    }
}

/// User data of an `xdg_surface`: its `wl_surface`, the serials of the
/// configures sent and not acked yet, and its popup (an index in
/// [`Fake::popups`]) once it has one.
pub struct XdgSurfaceData {
    pub surface: u32,
    pub state: std::sync::Mutex<(Vec<u32>, Option<usize>)>,
}

/// User data of an `xdg_popup`: its index in [`Fake::popups`].
pub struct PopupData {
    pub index: usize,
}

/// What the popups did, beside the request log.
#[derive(Default, Debug)]
pub struct PopupLog {
    /// Grabs taken (popup index), refused with `popup_done` (index), and
    /// the popups the compositor dismissed.
    pub grabs: Vec<usize>,
    pub refused: Vec<usize>,
    pub dismissed: Vec<usize>,
}

impl Fake {
    /// The seat's grab: the open grabbing popups, bottom to top.
    pub fn grab_chain(&self) -> Vec<usize> {
        self.grab_stack
            .iter()
            .copied()
            .filter(|&i| self.popups[i].open())
            .collect()
    }

    /// A press anywhere but the grab's client (a window, the desktop):
    /// every popup of the grab is dismissed, topmost first.
    pub fn dismiss_popups(&mut self) {
        for i in self.grab_chain().into_iter().rev() {
            self.dismiss(i);
        }
        self.grab_stack.clear();
    }

    /// The window `name` was unmapped: its popups are dismissed (limen's
    /// `popups_parent_unmapped`), and a grab of them ends.
    pub fn dismiss_popups_of(&mut self, name: &str) {
        let of: Vec<usize> = (0..self.popups.len())
            .filter(|&i| self.popups[i].open() && self.popups[i].parent.as_deref() == Some(name))
            .collect();
        for i in of.into_iter().rev() {
            self.dismiss(i);
        }
        let popups = &self.popups;
        self.grab_stack.retain(|&i| popups[i].open());
    }

    fn dismiss(&mut self, i: usize) {
        let p = &mut self.popups[i];
        if p.open() {
            p.dismissed = true;
            p.resource.popup_done();
            self.popup_log.dismissed.push(i);
            self.popup_keyboard_leaves(i);
        }
    }

    /// A grab takes the keyboard to its popup (limen: `keyboard.set_focus`
    /// on the grab's topmost popup).
    fn popup_keyboard_enters(&mut self, i: usize) {
        let surface = self.popups[i].surface;
        if let Some(s) = self.surfaces.get(&surface).cloned() {
            self.serial += 1;
            for k in &self.keyboards {
                k.enter(self.serial, &s, Vec::new());
                k.modifiers(self.serial, 0, 0, 0, 0);
            }
            self.keyboard_on_popup = Some(i);
        }
    }

    /// The grab of this popup ended: the keyboard leaves it (and goes back
    /// to a window, which is not metator's surface).
    fn popup_keyboard_leaves(&mut self, i: usize) {
        if self.keyboard_on_popup != Some(i) {
            return;
        }
        self.keyboard_on_popup = None;
        let surface = self.popups[i].surface;
        if let Some(s) = self.surfaces.get(&surface).cloned()
            && s.is_alive()
        {
            self.serial += 1;
            for k in &self.keyboards {
                k.leave(self.serial, &s);
            }
        }
    }

    /// The popup on this `wl_surface`, if it is one.
    pub fn popup_on(&self, surface: u32) -> Option<usize> {
        self.popups.iter().rposition(|p| p.surface == surface && !p.destroyed)
    }

    /// The `wl_surface` was committed: a popup's initial commit gets its
    /// configure.
    pub(crate) fn popup_committed(&mut self, surface: u32) {
        let Some(i) = self.popup_on(surface) else {
            return;
        };
        if self.popups[i].committed || self.popups[i].dismissed {
            return;
        }
        self.popups[i].committed = true;
        self.serial += 1;
        let serial = self.serial;
        let p = &self.popups[i];
        p.resource.configure(0, 0, 200, 300);
        if let Some(d) = p.xdg_surface.data::<XdgSurfaceData>() {
            d.state.lock().unwrap().0.push(serial);
        }
        p.xdg_surface.configure(serial);
    }

    /// A decoration is destroyed: a popup of it still there is one that
    /// outlived its parent.
    pub(crate) fn decoration_gone(&mut self, window: &str) {
        for (i, p) in self.popups.iter().enumerate() {
            if !p.destroyed && p.parent.as_deref() == Some(window) {
                self.popup_violations
                    .push(format!("popup {i} outlived the decoration of {window}"));
            }
        }
    }

    /// `limen_decoration_v1.get_popup`.
    pub(crate) fn decoration_get_popup(&mut self, window: &str, popup: &XdgPopup) {
        let Some(i) = popup.data::<PopupData>().map(|d| d.index) else {
            return;
        };
        if self.popups[i].parent.is_some() {
            self.errors.push(format!("invalid_popup: popup {i} has a parent"));
            return;
        }
        self.popups[i].parent = Some(window.to_owned());
    }

    fn popup_error(&mut self, on: &XdgWmBase, code: xdg_wm_base::Error, what: String) {
        self.errors.push(format!("{code:?}: {what}"));
        on.post_error(code, what);
    }
}

impl GlobalDispatch<XdgWmBase, ()> for Fake {
    fn bind(
        state: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<XdgWmBase>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        let base = init.init(resource, ());
        state.xdg_bases.push(base);
    }
}

impl Dispatch<XdgWmBase, ()> for Fake {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &XdgWmBase,
        request: xdg_wm_base::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_wm_base::Request::CreatePositioner { id } => {
                init.init(id, ());
            }
            xdg_wm_base::Request::GetXdgSurface { id, surface } => {
                init.init(
                    id,
                    XdgSurfaceData {
                        surface: surface.id().protocol_id(),
                        state: Default::default(),
                    },
                );
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgPositioner, ()> for Fake {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &XdgPositioner,
        _: xdg_positioner::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

/// The `xdg_wm_base` an `xdg_surface` was made with, to post errors on.
fn base_of(state: &Fake) -> Option<XdgWmBase> {
    state.xdg_bases.last().cloned()
}

impl Dispatch<XdgSurface, XdgSurfaceData> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        xdg_surface: &XdgSurface,
        request: xdg_surface::Request,
        data: &XdgSurfaceData,
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_surface::Request::GetPopup { id, parent, .. } => {
                let index = state.popups.len();
                let resource = init.init(id, PopupData { index });
                if parent.is_some() {
                    state.errors.push("a menu popup with an xdg parent".into());
                }
                state.popups.push(PopupState {
                    resource,
                    xdg_surface: xdg_surface.clone(),
                    surface: data.surface,
                    parent: None,
                    grabbed: false,
                    dismissed: false,
                    destroyed: false,
                    committed: false,
                });
                data.state.lock().unwrap().1 = Some(index);
            }
            xdg_surface::Request::AckConfigure { serial } => {
                let (pending, popup) = {
                    let mut s = data.state.lock().unwrap();
                    let known = s.0.iter().position(|&x| x == serial);
                    if let Some(at) = known {
                        s.0.drain(..=at);
                    }
                    (known.is_some(), s.1)
                };
                let role_gone = popup.is_none_or(|i| state.popups[i].destroyed);
                if !pending || role_gone {
                    if let Some(base) = base_of(state) {
                        state.popup_error(
                            &base,
                            xdg_wm_base::Error::InvalidSurfaceState,
                            format!("wrong configure serial {serial} (role gone: {role_gone})"),
                        );
                    }
                }
            }
            xdg_surface::Request::Destroy => {
                let popup = data.state.lock().unwrap().1;
                if let Some(i) = popup
                    && !state.popups[i].destroyed
                {
                    state.errors.push(format!("defunct_role_object: popup {i}"));
                    xdg_surface.post_error(
                        xdg_surface::Error::DefunctRoleObject,
                        "xdg_surface destroyed before its popup",
                    );
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<XdgPopup, PopupData> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &XdgPopup,
        request: xdg_popup::Request,
        data: &PopupData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let i = data.index;
        match request {
            xdg_popup::Request::Grab { serial, .. } => {
                if state.popups[i].committed {
                    state.errors.push(format!("invalid_grab: popup {i} is mapped"));
                    state.popups[i]
                        .resource
                        .post_error(xdg_popup::Error::InvalidGrab, "xdg_popup already is mapped");
                    return;
                }
                if state.refuse_grabs || !state.press_serials.contains(&serial) {
                    state.popup_log.refused.push(i);
                    state.dismiss(i);
                    return;
                }
                let top = state.grab_chain().last().copied();
                // The parent is a decoration: only right while no popup of
                // the grab is open. (A nested popup's parent would be the
                // topmost popup; metator makes none.)
                if let Some(top) = top {
                    if let Some(base) = base_of(state) {
                        state.popup_error(
                            &base,
                            xdg_wm_base::Error::NotTheTopmostPopup,
                            format!("popup {i} was not created on the topmost popup {top}"),
                        );
                    }
                    return;
                }
                state.popups[i].grabbed = true;
                state.grab_stack.push(i);
                state.popup_log.grabs.push(i);
                state.popup_keyboard_enters(i);
            }
            xdg_popup::Request::Destroy => {
                let chain = state.grab_chain();
                if chain.contains(&i) && chain.last() != Some(&i) {
                    if let Some(base) = base_of(state) {
                        state.popup_error(
                            &base,
                            xdg_wm_base::Error::NotTheTopmostPopup,
                            format!("popup {i} destroyed while not the topmost"),
                        );
                    }
                    return;
                }
                state.popup_keyboard_leaves(i);
                state.popups[i].destroyed = true;
                state.grab_stack.retain(|&g| g != i);
            }
            _ => {}
        }
    }
}

/// A `wl_pointer` of the fake seat (when it offers one): enter, motion
/// and buttons on metator's own surfaces, as the test says.
impl Dispatch<WlPointer, ()> for Fake {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlPointer,
        _: wl_pointer::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Fake {
    /// The pointer enters one of metator's surfaces at a point (leaving the
    /// one it was on).
    pub fn pointer_enter(&mut self, surface: u32, x: f64, y: f64) {
        let surface = self.surfaces[&surface].clone();
        if let Some(old) = self.pointer_on.take()
            && let Some(old) = self.surfaces.get(&old).cloned()
            && old.is_alive()
        {
            self.serial += 1;
            for p in &self.pointers {
                p.leave(self.serial, &old);
                if p.version() >= 5 {
                    p.frame();
                }
            }
        }
        self.serial += 1;
        for p in &self.pointers {
            p.enter(self.serial, &surface, x, y);
            if p.version() >= 5 {
                p.frame();
            }
        }
        self.pointer_on = Some(surface.id().protocol_id());
    }

    /// A button goes down or up where the pointer is; a press's serial is
    /// one a popup may grab with.
    pub fn pointer_button(&mut self, button: u32, pressed: bool) {
        self.serial += 1;
        let serial = self.serial;
        if pressed {
            self.press_serials.push(serial);
        }
        let state = if pressed {
            wl_pointer::ButtonState::Pressed
        } else {
            wl_pointer::ButtonState::Released
        };
        for p in &self.pointers {
            p.button(serial, 0, button, state);
            if p.version() >= 5 {
                p.frame();
            }
        }
    }

    /// A key on metator's surface with the keyboard (Linux key code).
    pub fn keyboard_key(&mut self, code: u32, pressed: bool) {
        self.serial += 1;
        let serial = self.serial;
        if pressed {
            self.press_serials.push(serial);
        }
        let state = if pressed {
            wayland_server::protocol::wl_keyboard::KeyState::Pressed
        } else {
            wayland_server::protocol::wl_keyboard::KeyState::Released
        };
        for k in &self.keyboards {
            k.key(serial, 0, code, state);
        }
    }
}

/// Popups by index, for messages.
pub fn describe(popups: &[PopupState]) -> BTreeMap<usize, String> {
    popups
        .iter()
        .enumerate()
        .map(|(i, p)| {
            (
                i,
                format!(
                    "{:?} grabbed {} dismissed {} destroyed {}",
                    p.parent, p.grabbed, p.dismissed, p.destroyed
                ),
            )
        })
        .collect()
}
