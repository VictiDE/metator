//! Layer-shell surfaces (the shell's bar, wallpapers) as the compositor
//! reports them.
//!
//! limen arranges them itself and reports the usable area that is left on
//! each output, which is what the layouts use. metator only keeps what it is
//! told, for later use (hiding the bar for a fullscreen window, focusing an
//! on-demand surface).

use limen_protocols::window_management::client::limen_layer_v1::{self, KeyboardInteractivity, Layer, LimenLayerV1};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};

use crate::conn::Wm;
use crate::geom::IRect;
use crate::model::OutputId;

use super::{LayerId, Mirror};

/// One layer surface.
pub struct MirrorLayer {
    pub proxy: LimenLayerV1,
    pub namespace: Option<String>,
    pub output: Option<OutputId>,
    pub layer: Option<Layer>,
    pub keyboard_interactivity: Option<KeyboardInteractivity>,
    pub geometry: Option<IRect>,
}

impl Mirror {
    pub fn add_layer(&mut self, proxy: LimenLayerV1) -> LayerId {
        let id = LayerId(self.next());
        self.layer_ids.insert(proxy.id(), id);
        self.layers.insert(
            id,
            MirrorLayer {
                proxy,
                namespace: None,
                output: None,
                layer: None,
                keyboard_interactivity: None,
                geometry: None,
            },
        );
        id
    }

    pub fn remove_layer(&mut self, id: LayerId) {
        if let Some(layer) = self.layers.remove(&id) {
            self.layer_ids.remove(&layer.proxy.id());
            layer.proxy.destroy();
        }
    }
}

fn known<T>(value: WEnum<T>) -> Option<T> {
    match value {
        WEnum::Value(v) => Some(v),
        WEnum::Unknown(_) => None,
    }
}

impl Dispatch<LimenLayerV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        proxy: &LimenLayerV1,
        event: limen_layer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use limen_layer_v1::Event;

        let Some(id) = wm.mirror.layer_id(&proxy.id()) else {
            return;
        };
        if let Event::Closed = event {
            wm.mirror.remove_layer(id);
            return;
        }
        let output = match &event {
            Event::Output { output } => wm.mirror.output_id(&output.id()),
            _ => None,
        };
        let layer = wm.mirror.layers.get_mut(&id).expect("mirrored layer exists");
        match event {
            Event::Namespace { namespace } => layer.namespace = Some(namespace),
            Event::Output { .. } => layer.output = output,
            Event::Layer { layer: value } => layer.layer = known(value),
            Event::KeyboardInteractivity { interactivity } => layer.keyboard_interactivity = known(interactivity),
            Event::Geometry { x, y, width, height } => layer.geometry = Some(IRect::new(x, y, width, height)),
            other => tracing::debug!("layer {}: ignored {other:?}", id.0),
        }
    }
}
