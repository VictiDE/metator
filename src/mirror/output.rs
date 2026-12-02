//! Outputs as the compositor reports them.

use limen_protocols::window_management::client::limen_output_v1::{self, LimenOutputV1};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};

use crate::conn::{Pending, Wm};
use crate::geom::IRect;
use crate::model::{Input, OutputId};

use super::Mirror;

/// One output.
pub struct MirrorOutput {
    pub proxy: LimenOutputV1,
    /// The name of the matching wl_output global.
    pub wl_output: Option<u32>,
    /// The connector name (`DP-1`; `HEADLESS-1` on limen's headless
    /// backend). It survives unplugging, unlike the wl_output name.
    pub name: Option<String>,
    /// Make, model and serial number from the EDID, each if it says it.
    pub make: Option<String>,
    pub model: Option<String>,
    pub serial_number: Option<String>,
    pub geometry: Option<IRect>,
    /// Physical pixels per logical pixel, as limen says it: in 120ths
    /// (`limen_output_v1.scale`), exact.
    pub scale120: u32,
    /// The same as a number, for drawing (frames at the output's scale).
    pub scale: f64,
    pub usable_area: Option<IRect>,
    /// The compositor's primary output (`primary`), and whether the model
    /// has not heard it yet.
    pub primary: bool,
    primary_changed: bool,
    /// How the content is turned on the monitor (`limen_output_v1.transform`,
    /// a `wl_output.transform` value; 0 until limen says, with capability
    /// `output_details`).
    pub transform: i32,
    /// The current mode: width and height in physical pixels, refresh in
    /// mHz (`limen_output_v1.mode`).
    pub mode: Option<[i32; 3]>,
    /// The modes the monitor offers: width, height, refresh (mHz), flags
    /// (1: preferred) (`limen_output_v1.modes`).
    pub modes: Vec<[i32; 4]>,
    /// Room kept free at each side (left, top, right, bottom), taken from
    /// the usable area (`crate::clients`, struts).
    pub struts: [i32; 4],
    /// The model knows about this output.
    announced: bool,
    /// Geometry or usable area changed since the model last heard.
    changed: bool,
}

impl MirrorOutput {
    /// The area to lay windows out in: the usable area, or the whole output
    /// until the compositor says otherwise.
    pub fn area(&self) -> Option<IRect> {
        self.usable_area.or(self.geometry).map(|a| shrink(a, self.struts))
    }

    /// Takes these struts; returns whether they changed (the area then
    /// goes to the model with the next update).
    pub fn set_struts(&mut self, struts: [i32; 4]) -> bool {
        if self.struts == struts {
            return false;
        }
        self.struts = struts;
        self.changed = true;
        true
    }

    /// What monitor this is, when the compositor said make, model and a
    /// serial number: without a serial number two monitors of a kind look
    /// the same, so there is no identity then.
    pub fn identity(&self) -> Option<String> {
        let serial = self.serial_number.as_deref().filter(|s| !s.is_empty())?;
        Some(format!(
            "{}\u{1f}{}\u{1f}{serial}",
            self.make.as_deref().unwrap_or_default(),
            self.model.as_deref().unwrap_or_default()
        ))
    }

    /// A name that stays the same across a removal and return of the
    /// output, as far as the protocol lets metator know one.
    pub fn key(&self) -> String {
        if let Some(name) = &self.name {
            return name.clone();
        }
        match self.wl_output {
            Some(name) => format!("wl_output-{name}"),
            None => format!("limen_output-{}", self.proxy.id().protocol_id()),
        }
    }
}

impl Mirror {
    pub fn add_output(&mut self, proxy: LimenOutputV1) -> OutputId {
        let id = OutputId(self.next());
        self.output_ids.insert(proxy.id(), id);
        self.outputs.insert(
            id,
            MirrorOutput {
                proxy,
                wl_output: None,
                name: None,
                make: None,
                model: None,
                serial_number: None,
                geometry: None,
                scale120: crate::grid::DEFAULT_SCALE,
                scale: 1.0,
                usable_area: None,
                transform: 0,
                mode: None,
                modes: Vec::new(),
                struts: [0; 4],
                primary: false,
                primary_changed: false,
                announced: false,
                changed: false,
            },
        );
        id
    }

    pub fn remove_output(&mut self, id: OutputId) -> bool {
        let Some(output) = self.outputs.remove(&id) else {
            return false;
        };
        self.output_ids.remove(&output.proxy.id());
        output.proxy.destroy();
        output.announced
    }

    /// Model inputs for outputs that appeared or changed since the last
    /// update. Outputs that have not reported an area yet wait.
    pub fn output_inputs(&mut self) -> Vec<Input> {
        let mut inputs = Vec::new();
        for (&id, output) in &mut self.outputs {
            let Some(area) = output.area() else {
                continue;
            };
            if !output.announced {
                // limen sends the identity before the first update.
                inputs.push(Input::OutputIdentity {
                    id,
                    identity: output.identity(),
                });
                inputs.push(Input::OutputAdded {
                    id,
                    key: output.key(),
                    area,
                });
                output.announced = true;
            } else if output.changed {
                inputs.push(Input::OutputChanged { id, area });
            }
            if std::mem::take(&mut output.primary_changed) {
                inputs.push(Input::OutputPrimary {
                    id,
                    primary: output.primary,
                });
            }
            output.changed = false;
        }
        inputs
    }
}

impl Dispatch<LimenOutputV1, ()> for Wm {
    fn event(
        wm: &mut Self,
        proxy: &LimenOutputV1,
        event: limen_output_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use limen_output_v1::Event;

        let Some(id) = wm.mirror.output_id(&proxy.id()) else {
            return;
        };
        if let Event::Removed = event {
            if wm.mirror.remove_output(id) {
                wm.pending.push(Pending::Input(Input::OutputRemoved { id }));
            }
            return;
        }
        let output = wm.mirror.outputs.get_mut(&id).expect("mirrored output exists");
        match event {
            Event::WlOutput { name } => output.wl_output = Some(name),
            Event::Name { name } => output.name = Some(name),
            Event::Identity {
                make,
                model,
                serial_number,
            } => {
                output.make = make;
                output.model = model;
                output.serial_number = serial_number;
            }
            Event::Geometry { x, y, width, height } => {
                output.geometry = Some(IRect::new(x, y, width, height));
                output.changed = true;
            }
            Event::Scale { scale } => {
                output.scale120 = scale.max(1);
                output.scale = f64::from(output.scale120) / 120.0;
            }
            Event::Primary { primary } => {
                output.primary = primary != 0;
                output.primary_changed = true;
            }
            Event::UsableArea { x, y, width, height } => {
                output.usable_area = Some(IRect::new(x, y, width, height));
                output.changed = true;
            }
            Event::Transform { transform } => output.transform = transform,
            Event::Mode { width, height, refresh } => output.mode = Some([width, height, refresh]),
            Event::Modes { modes } => {
                output.modes = modes
                    .as_chunks::<16>()
                    .0
                    .iter()
                    .map(|m| {
                        let int = |i: usize| i32::from_ne_bytes([m[i], m[i + 1], m[i + 2], m[i + 3]]);
                        [int(0), int(4), int(8), int(12)]
                    })
                    .collect();
            }
            other => tracing::debug!("output {}: ignored {other:?}", id.0),
        }
    }
}

/// An area less struts (left, top, right, bottom); never smaller than a
/// quarter of each side of it (struts that would leave less are cut).
pub fn shrink(area: IRect, struts: [i32; 4]) -> IRect {
    if struts == [0; 4] {
        return area;
    }
    let [l, t, r, b] = struts.map(|s| s.max(0));
    let fit = |a: i32, b: i32, len: i32| {
        let room = len - len / 4;
        if a + b <= room {
            (a, b)
        } else if a + b == 0 {
            (0, 0)
        } else {
            // Cut in proportion.
            let a2 = (i64::from(a) * i64::from(room) / i64::from(a + b)) as i32;
            (a2, room - a2)
        }
    };
    let (l, r) = fit(l, r, area.w);
    let (t, b) = fit(t, b, area.h);
    IRect::new(area.x + l, area.y + t, area.w - l - r, area.h - t - b)
}
