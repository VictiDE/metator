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

/// What a previous window manager left of the window's node
/// (`current_node`, `current_clip`): told only for windows that were placed
/// before metator bound.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurrentNode {
    /// Target of the box's top-left corner.
    pub position: Point,
    /// Target box size; 0 follows the content.
    pub size: Size,
    pub scale: f64,
    pub opacity: f64,
    /// Whether the previous window manager showed it. A node metator makes
    /// starts shown regardless.
    pub shown: bool,
    /// x, y, width, height and the four radii, if it is clipped.
    pub clip: Option<([i32; 4], [f64; 4])>,
}

/// What was last sent for a window, so only changes go out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sent {
    pub position: Option<Point>,
    pub proposed: Option<Size>,
    /// Nodes start shown, also those of windows a previous window manager
    /// hid.
    pub visible: bool,
    pub states: Option<u32>,
    /// The group (its workspace's strip, or its free windows) the node was
    /// put in; positions are sent relative to it.
    pub group: Option<crate::conn::GroupKey>,
}

impl Sent {
    /// What a new node has: nothing sent yet, shown, and, for a window that
    /// was placed before, the position it keeps.
    pub fn for_new_node(current: Option<&CurrentNode>) -> Sent {
        Sent {
            position: current.map(|c| c.position),
            ..Sent::default()
        }
    }
}

impl Default for Sent {
    fn default() -> Self {
        Sent {
            position: None,
            proposed: None,
            visible: true,
            states: None,
            group: None,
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
    /// Set only for a window that was placed before metator bound.
    pub current: Option<CurrentNode>,
    /// What a previous window manager kept with the window (`tag`), and
    /// what metator last kept (`set_tag`).
    pub tag: Option<String>,
    pub sent_tag: Option<String>,
    /// Whether limen was told the window is secret (`set_secret`); `None`
    /// before the window was looked at.
    pub sent_secret: Option<bool>,
    /// A modal dialog (`modal`).
    pub modal: bool,
    /// The icon the window named for itself (`icon`), if any.
    pub icon: Option<String>,
    /// The pictures of its own icon (`icon_image`), straight RGBA.
    pub icon_images: Vec<crate::chrome::icons::IconImage>,
    /// Counts the icons the window set, so a new one is noticed.
    pub icon_serial: u64,
    /// Asks for attention (`urgent`), as limen says.
    pub urgent: bool,
    /// The process of its client (`pid`), when limen knows it.
    pub pid: Option<u32>,
    /// The identifier `ext-foreign-toplevel-list-v1` gives it
    /// (`capture_identifier`): what the shell captures it by.
    pub capture_id: Option<String>,
    /// The output its program was started from (`crate::launch`), read
    /// from the process when limen says the pid.
    pub launched_on: Option<String>,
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
            current: None,
            tag: None,
            sent_tag: None,
            sent_secret: None,
            modal: false,
            icon: None,
            icon_images: Vec::new(),
            icon_serial: 0,
            urgent: false,
            pid: None,
            capture_id: None,
            launched_on: None,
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
            Event::Dimensions { width, height, serial } => {
                let size = Size::new(width, height);
                window.dimensions = Some(size);
                wm.pending.push(Pending::Committed { id, size, serial });
            }
            Event::DecorationHint { hint } => {
                window.decoration_hint = match hint {
                    WEnum::Value(hint) => Some(hint),
                    WEnum::Unknown(_) => None,
                };
            }
            // xdg-activation, as limen judged it: the model decides.
            Event::ActivationRequested { .. } => {
                wm.pending.push(Pending::Input(Input::Activation { id }));
            }
            // A taskbar, on the person's behalf: what the bindings do
            // (`crate::clients`).
            Event::TaskbarRequest { request, .. } => {
                if let Some(input) =
                    crate::clients::taskbar_request(request).and_then(|r| crate::clients::taskbar_input(id, r))
                {
                    wm.pending.push(Pending::Input(input));
                }
            }
            Event::Urgent { urgent } => {
                window.urgent = urgent != 0;
                wm.pending.push(Pending::Input(Input::Urgent {
                    id,
                    urgent: urgent != 0,
                }));
            }
            // Shared on its own (`capture_marks`).
            Event::Cast { sessions } => {
                wm.pending.push(Pending::Input(Input::Cast { id, cast: sessions > 0 }));
            }
            Event::CurrentNode {
                x,
                y,
                width,
                height,
                scale,
                opacity,
                shown,
            } => {
                window.current = Some(CurrentNode {
                    position: Point::new(x, y),
                    size: Size::new(width, height),
                    scale,
                    opacity,
                    shown: shown != 0,
                    clip: None,
                });
            }
            Event::CurrentClip {
                x,
                y,
                width,
                height,
                radius_top_left,
                radius_top_right,
                radius_bottom_right,
                radius_bottom_left,
            } => {
                if let Some(current) = &mut window.current {
                    current.clip = Some((
                        [x, y, width, height],
                        [
                            radius_top_left,
                            radius_top_right,
                            radius_bottom_right,
                            radius_bottom_left,
                        ],
                    ));
                }
            }
            // Kept as sent: the same tag is not sent again.
            Event::Tag { tag } => {
                window.sent_tag = Some(tag.clone());
                window.tag = Some(tag);
            }
            Event::Modal { modal } => window.modal = modal != 0,
            // The client's credentials; a pid that is not one is no pid.
            Event::CaptureIdentifier { identifier } => window.capture_id = Some(identifier),
            Event::Pid { pid, .. } => {
                window.pid = u32::try_from(pid).ok().filter(|&p| p > 0);
                window.launched_on = window.pid.and_then(crate::launch::of_process);
            }
            // A new icon: its name, then its pictures, before one update.
            Event::Icon { name } => {
                window.icon = name;
                window.icon_images.clear();
                window.icon_serial += 1;
            }
            Event::IconImage { fd, size, scale } => {
                use std::os::unix::fs::FileExt;
                let file = std::fs::File::from(fd);
                let mut bytes = vec![
                    0u8;
                    (size as usize)
                        .saturating_mul(size as usize)
                        .saturating_mul(4)
                        .min(64 << 20)
                ];
                match file
                    .read_exact_at(&mut bytes, 0)
                    .ok()
                    .and_then(|()| crate::chrome::icons::from_argb8888(size, &bytes))
                {
                    Some(rgba) => {
                        window
                            .icon_images
                            .push(crate::chrome::icons::IconImage { size, scale, rgba });
                        window.icon_serial += 1;
                    }
                    None => tracing::debug!("window {}: an icon image of {size} px could not be read", id.0),
                }
            }
            other => tracing::debug!("window {}: ignored {other:?}", id.0),
        }
    }
}
