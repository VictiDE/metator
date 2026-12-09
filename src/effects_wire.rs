//! Effects over windows on the wire (`crate::effects` decides them):
//! `limen_window_effects_v1` objects for the windows that have any, window
//! shaders made from their files (`limen_window_shader_v1`), and what limen
//! says of a shader (refused, switched off: logged, a notification, and it
//! is not used again until the configuration changes).
//!
//! Only to a compositor whose capabilities have `window_effects`: an
//! older limen gets the opacity alone (the node's), and no request it
//! would not know.

use std::collections::BTreeMap;
use std::os::fd::AsFd;

use limen_protocols::window_management::client::limen_window_effects_v1::LimenWindowEffectsV1;
use limen_protocols::window_management::client::limen_window_manager_v1::{Capabilities, WindowShaderFlags};
use limen_protocols::window_management::client::limen_window_shader_v1::{self, LimenWindowShaderV1};
use wayland_client::{Connection, Dispatch, QueueHandle};

use crate::conn::Wm;
use crate::effects::{Sent, ShaderId};
use crate::model::{Targets, WindowId};

/// The state of this part of the connection.
#[derive(Default)]
pub struct EffectsWire {
    /// Each window's effects object and what it was sent.
    objects: BTreeMap<WindowId, (LimenWindowEffectsV1, Sent)>,
    /// The window shaders made, by file and whether animated.
    shaders: BTreeMap<(String, bool), Shader>,
    /// Shader messages for the log and a notification, from the events.
    failures: Vec<(String, String)>,
}

struct Shader {
    proxy: Option<LimenWindowShaderV1>,
    /// Refused or switched off: not used again until the configuration
    /// changes.
    failed: bool,
}

/// User data of a window shader: its file.
pub struct ShaderData {
    pub path: String,
    pub animated: bool,
}

/// Whether limen draws effects (`limen_window_manager_v1.capabilities`).
pub fn supported(capabilities: u32) -> bool {
    capabilities & Capabilities::WindowEffects.bits() != 0
}

impl EffectsWire {
    /// A window is gone: its effects object went with it.
    pub fn forget(&mut self, id: WindowId) {
        if let Some((object, _)) = self.objects.remove(&id) {
            object.destroy();
        }
    }

    /// The configuration changed: shaders that failed are tried again
    /// (their files may be fixed), and those no longer named go.
    pub fn configuration_changed(&mut self, files: &[(String, bool)]) {
        // Shader ids are the new configuration's: every window's shader is
        // sent again.
        for (_, sent) in self.objects.values_mut() {
            if sent.shader.is_some() {
                sent.shader = Some(ShaderId(u32::MAX));
            }
        }
        self.shaders.retain(|key, shader| {
            let keep = files.contains(key) && !shader.failed;
            if !keep && let Some(p) = shader.proxy.take() {
                p.destroy();
            }
            keep
        });
    }
}

impl Wm {
    /// After focus, in the update: every window's effects as the targets
    /// say, sent where they changed.
    pub(crate) fn sync_effects(&mut self, targets: &Targets, qh: &QueueHandle<Wm>) {
        for (path, message) in std::mem::take(&mut self.wire.effects.failures) {
            tracing::warn!("the window shader {path} is not used: {message}");
            (self.spawn)(
                &[
                    "notify-send".to_owned(),
                    "--app-name=metator".to_owned(),
                    "Window shader switched off".to_owned(),
                    format!("{path}: {message}"),
                ],
                &[],
            );
        }
        if !supported(self.mirror.capabilities) {
            return;
        }
        let palette = self.chrome.palette();
        let dark = self.chrome.dark();
        let shaders = self.model.shaders().clone();
        let windows: Vec<_> = self
            .mirror
            .windows
            .iter()
            .filter_map(|(id, w)| Some((*id, w.proxy.clone(), targets.windows.get(id)?)))
            .collect();
        for (id, proxy, target) in windows {
            let id = &id;
            let mut want = Sent::resolve(&target.effects, &palette, dark);
            // A shader: made at first use; one that failed is none.
            let shader = match want.shader.and_then(|s| shaders.get(s)) {
                Some((path, animated)) => self.window_shader(path, *animated, qh),
                None => None,
            };
            if shader.is_none() {
                want.shader = None;
            }
            let entry = self.wire.effects.objects.get(id);
            let before = entry.map(|(_, sent)| *sent).unwrap_or_default();
            if entry.is_none() && want == Sent::default() {
                continue;
            }
            if want == before {
                continue;
            }
            let object = match entry {
                Some((object, _)) => object.clone(),
                None => proxy.get_effects(qh, ()),
            };
            send(&object, &before, &want, shader.as_ref());
            self.wire.effects.objects.insert(*id, (object, want));
        }
    }

    /// The window shader of `path`, made (and its source read) at first
    /// use; `None` when it failed or cannot be read.
    fn window_shader(&mut self, path: &str, animated: bool, qh: &QueueHandle<Wm>) -> Option<LimenWindowShaderV1> {
        let key = (path.to_owned(), animated);
        if let Some(shader) = self.wire.effects.shaders.get(&key) {
            return if shader.failed { None } else { shader.proxy.clone() };
        }
        let made = std::fs::File::open(path)
            .and_then(|file| Ok((file.metadata()?.len(), file)))
            .map_err(|e| e.to_string())
            .and_then(|(len, file)| {
                let size = u32::try_from(len).map_err(|_| "the file is too large".to_owned())?;
                let flags = if animated {
                    WindowShaderFlags::Animated
                } else {
                    WindowShaderFlags::None
                };
                Ok(self.manager.create_window_shader(
                    file.as_fd(),
                    size,
                    flags,
                    qh,
                    ShaderData {
                        path: path.to_owned(),
                        animated,
                    },
                ))
            });
        match made {
            Ok(proxy) => {
                self.wire.effects.shaders.insert(
                    key,
                    Shader {
                        proxy: Some(proxy.clone()),
                        failed: false,
                    },
                );
                Some(proxy)
            }
            Err(e) => {
                self.wire
                    .effects
                    .failures
                    .push((path.to_owned(), format!("cannot be read: {e}")));
                self.wire.effects.shaders.insert(
                    key,
                    Shader {
                        proxy: None,
                        failed: true,
                    },
                );
                None
            }
        }
    }
}

/// The requests that change `before` into `want` (all of them for a new
/// object, whose `before` is the default: nothing).
fn send(object: &LimenWindowEffectsV1, before: &Sent, want: &Sent, shader: Option<&LimenWindowShaderV1>) {
    if want.corner != before.corner {
        let r = want.corner;
        object.set_corner_radius(r, r, r, r);
    }
    if want.shadow != before.shadow {
        let (color, radius, dx, dy, spread) = want.shadow;
        object.set_shadow(color, radius, dx, dy, spread);
    }
    if want.blur != before.blur {
        let (sigma, tint, saturation) = want.blur;
        object.set_blur(sigma, tint, saturation);
    }
    if want.dim != before.dim {
        let (amount, color) = want.dim;
        object.set_dim(amount, color);
    }
    if want.color != before.color {
        let (saturation, brightness, tint) = want.color;
        object.set_color(saturation, brightness, tint);
    }
    if want.shader != before.shader {
        object.set_shader(shader);
    }
}

wayland_client::delegate_noop!(Wm: ignore LimenWindowEffectsV1);

impl Dispatch<LimenWindowShaderV1, ShaderData> for Wm {
    fn event(
        wm: &mut Self,
        _: &LimenWindowShaderV1,
        event: limen_window_shader_v1::Event,
        data: &ShaderData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            limen_window_shader_v1::Event::Ready => {
                tracing::info!("the window shader {} is ready", data.path);
            }
            limen_window_shader_v1::Event::Failed { message } => {
                let key = (data.path.clone(), data.animated);
                if let Some(shader) = wm.wire.effects.shaders.get_mut(&key) {
                    shader.failed = true;
                }
                wm.wire.effects.failures.push((data.path.clone(), message));
                // The windows that use it are sent none at the next update.
                for (_, sent) in wm.wire.effects.objects.values_mut() {
                    if sent.shader.is_some() {
                        sent.shader = Some(ShaderId(u32::MAX));
                    }
                }
                wm.manager.update_dirty();
            }
            _ => {}
        }
    }
}
