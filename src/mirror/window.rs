//! Windows as the compositor reports them.

use limen_protocols::window_management::client::limen_node_v1::LimenNodeV1;
use limen_protocols::window_management::client::limen_window_v1::{self, LimenWindowV1};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

use crate::conn::{Pending, Wm};
use crate::geom::{Point, Size};
use crate::model::{Input, WindowId};

use super::Mirror;

/// `size_hints` of a window: 0 means no limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SizeHints {
    pub min: Size,
    pub max: Size,
}

/// What was last sent for a window, so only changes go out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sent {
    pub position: Option<Point>,
    pub proposed: Option<Size>,
    /// Nodes start shown.
    pub visible: bool,
    pub states: Option<u32>,
}

impl Default for Sent {
    fn default() -> Self {
        Sent {
            position: None,
            proposed: None,
            visible: true,
            states: None,
        }
    }
}

/// One window.
pub struct MirrorWindow {
    pub proxy: LimenWindowV1,
    /// Created in the first update after the window appears.
    pub node: Option<LimenNodeV1>,
    pub identifier: Option<String>,
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub parent: Option<WindowId>,
    pub size_hints: SizeHints,
    pub dimensions: Option<Size>,
    pub decoration_hint: Option<limen_window_v1::DecorationHint>,
    pub sent: Sent,
}

impl MirrorWindow {
    fn new(proxy: LimenWindowV1) -> MirrorWindow {
        MirrorWindow {
            proxy,
            node: None,
            identifier: None,
            app_id: None,
            title: None,
            parent: None,
            size_hints: SizeHints::default(),
            dimensions: None,
            decoration_hint: None,
            sent: Sent::default(),
        }
    }
}

impl Mirror {
    pub fn add_window(&mut self, proxy: LimenWindowV1) -> WindowId {
        let id = WindowId(self.next());
        self.window_ids.insert(proxy.id(), id);
        self.windows.insert(id, MirrorWindow::new(proxy));
        id
    }

    /// Forgets a window and destroys its objects.
    pub fn remove_window(&mut self, id: WindowId) {
        if let Some(window) = self.windows.remove(&id) {
            self.window_ids.remove(&window.proxy.id());
            if let Some(node) = window.node {
                node.destroy();
            }
            window.proxy.destroy();
        }
        self.stack.retain(|&w| w != id);
    }
}

impl Dispatch<LimenWindowV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        proxy: &LimenWindowV1,
        event: limen_window_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use limen_window_v1::Event;

        let Some(id) = wm.mirror.window_id(&proxy.id()) else {
            return;
        };
        if let Event::Closed = event {
            tracing::debug!("window {} closed", id.0);
            wm.mirror.remove_window(id);
            wm.pending.push(Pending::Input(Input::WindowClosed { id }));
            return;
        }
        // Move, resize, maximize, fullscreen and minimize requests (`wire.rs`).
        if let Some(request) = crate::wire::window_request(&wm.mirror, &event) {
            wm.pending.push(Pending::Input(Input::Request { id, request }));
            return;
        }
        let parent = match &event {
            Event::Parent { parent } => parent.as_ref().and_then(|p| wm.mirror.window_id(&p.id())),
            _ => None,
        };
        let window = wm.mirror.windows.get_mut(&id).expect("mirrored window exists");
        match event {
            Event::Identifier { identifier } => window.identifier = Some(identifier),
            Event::AppId { app_id } => window.app_id = app_id,
            Event::Title { title } => window.title = title,
            Event::Parent { .. } => window.parent = parent,
            Event::SizeHints {
                min_width,
                min_height,
                max_width,
                max_height,
            } => {
                window.size_hints = SizeHints {
                    min: Size::new(min_width, min_height),
                    max: Size::new(max_width, max_height),
                };
            }
            Event::Dimensions { width, height } => {
                let size = Size::new(width, height);
                window.dimensions = Some(size);
                wm.pending.push(Pending::Input(Input::WindowResized { id, size }));
            }
            Event::DecorationHint { hint } => {
                window.decoration_hint = match hint {
                    WEnum::Value(hint) => Some(hint),
                    WEnum::Unknown(_) => None,
                };
            }
            other => tracing::debug!("window {}: ignored {other:?}", id.0),
        }
    }
}
