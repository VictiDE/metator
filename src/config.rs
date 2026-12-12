//! Turning `metator.toml` (through victi-config) into what the parts of
//! metator take.

use std::path::PathBuf;

use victi_config::{MetatorConfig, StackingConfig, WorkspaceConfig};

use crate::layout::{Centre, Kind, LayoutParams, Orientation, Presets};
use crate::model::{Mode, NamedWorkspace};
use crate::stack::snap::{SnapSettings, Zone};

/// `[hot_corners]` as metator runs it: the person's entries, and the
/// overview's corner (`[overview] hot_corner`) as one more entry for every
/// output with `toggle-overview`, unless an entry of every output for that
/// corner is there already (an entry of one output wins on that output
/// anyway, `crate::corners`).
pub fn hot_corners(config: &MetatorConfig) -> victi_config::HotCornersConfig {
    let mut corners = config.hot_corners.clone();
    if let Some(corner) = config.overview.hot_corner.corner()
        && !corners
            .corners
            .iter()
            .any(|c| c.corner == corner && c.on_output.is_none())
    {
        corners.corners.push(victi_config::HotCorner::new(
            corner,
            victi_config::Action::ToggleOverview,
        ));
    }
    corners
}

impl From<victi_config::LayoutKind> for Kind {
    fn from(kind: victi_config::LayoutKind) -> Kind {
        use victi_config::LayoutKind as K;
        match kind {
            K::Columns => Kind::Columns,
            K::MasterStack => Kind::MasterStack,
            K::Monocle => Kind::Monocle,
            K::Grid => Kind::Grid,
            K::Spiral => Kind::Spiral,
            K::Dwindle => Kind::Dwindle,
        }
    }
}

impl From<Kind> for victi_config::LayoutKind {
    fn from(kind: Kind) -> victi_config::LayoutKind {
        use victi_config::LayoutKind as K;
        match kind {
            Kind::Columns => K::Columns,
            Kind::MasterStack => K::MasterStack,
            Kind::Monocle => K::Monocle,
            Kind::Grid => K::Grid,
            Kind::Spiral => K::Spiral,
            Kind::Dwindle => K::Dwindle,
            // victi-config has no scripted layouts yet: nothing turns one
            // into its configuration (`actions::parse` takes built-in
            // names only); if something did, the scripted layouts' own
            // fallback is the nearest.
            Kind::Script(_) => K::Grid,
        }
    }
}

impl From<victi_config::Orientation> for Orientation {
    fn from(o: victi_config::Orientation) -> Orientation {
        match o {
            victi_config::Orientation::Left => Orientation::Left,
            victi_config::Orientation::Top => Orientation::Top,
            victi_config::Orientation::Right => Orientation::Right,
            victi_config::Orientation::Bottom => Orientation::Bottom,
        }
    }
}

impl From<victi_config::Centre> for Centre {
    fn from(c: victi_config::Centre) -> Centre {
        match c {
            victi_config::Centre::Never => Centre::Never,
            victi_config::Centre::Always => Centre::Always,
            victi_config::Centre::OnOverflow => Centre::OnOverflow,
        }
    }
}

impl From<victi_config::SnapZone> for Zone {
    fn from(z: victi_config::SnapZone) -> Zone {
        use victi_config::SnapZone as Z;
        match z {
            Z::Left => Zone::Left,
            Z::Right => Zone::Right,
            Z::TopLeft => Zone::TopLeft,
            Z::TopRight => Zone::TopRight,
            Z::BottomLeft => Zone::BottomLeft,
            Z::BottomRight => Zone::BottomRight,
            Z::Maximize => Zone::Maximize,
        }
    }
}

/// The layout parameters of a configuration: `[columns]` and `[layout]`.
pub fn layout_params(config: &MetatorConfig) -> LayoutParams {
    let columns = &config.columns;
    let layout = &config.layout;
    LayoutParams {
        default_width: columns.default_width,
        gap: columns.gap,
        outer_gap: columns.outer_gap,
        centre: columns.centre.into(),
        centre_single: columns.centre_single,
        presets: Presets::new(&columns.presets),
        height_presets: Presets::new(&columns.height_presets),
        master_ratio: layout.master_stack.ratio,
        masters: layout.master_stack.masters as usize,
        orientation: layout.master_stack.orientation.into(),
        split_ratio: layout.spiral.ratio,
    }
}

/// The layout new workspaces get and the layouts the cycle goes through
/// (`[layout] default` and `cycle`).
pub fn layouts(config: &MetatorConfig) -> (Kind, Vec<Kind>) {
    (
        config.layout.default.into(),
        config.layout.cycle.iter().map(|k| (*k).into()).collect(),
    )
}

/// `[stacking]`: snapping and magnetic edges.
pub fn snap_settings(stacking: &StackingConfig) -> SnapSettings {
    SnapSettings {
        enabled: stacking.snap,
        edge: f64::from(stacking.snap_edge),
        corner: stacking.snap_corner,
        magnet: stacking.magnet as i32,
    }
}

/// `[[workspaces]]`.
pub fn named_workspaces(list: &[WorkspaceConfig]) -> Vec<NamedWorkspace> {
    list.iter()
        .map(|w| NamedWorkspace {
            name: w.name.clone(),
            output: w.output.clone(),
            layout: w.layout.map(Into::into),
        })
        .collect()
}

/// `[layout.struts]`: left, top, right, bottom.
pub fn struts(config: &MetatorConfig) -> [u32; 4] {
    let s = config.layout.struts;
    [s.left, s.top, s.right, s.bottom]
}

/// Where the remembered sizes and places are kept: `[stacking] state_file`,
/// else the file `METATOR_STATE_FILE` names, else nowhere.
pub fn state_file(stacking: &StackingConfig) -> Option<PathBuf> {
    stacking.state_path().or_else(|| {
        std::env::var_os("METATOR_STATE_FILE")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
    })
}

/// The mode to start in (an older file's `tiling` with scrolling columns is
/// scrolling: victi-config's `MetatorConfig::resolve`).
pub fn start_mode(config: &MetatorConfig) -> Mode {
    config.mode.into()
}

/// The configuration directory to use when none is given:
/// `$XDG_CONFIG_HOME/victi` or `~/.config/victi`.
pub fn default_dir() -> Option<PathBuf> {
    victi_config::config_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(source: &str) -> MetatorConfig {
        victi_config::load_str(std::path::Path::new("metator.toml"), source).expect("valid configuration")
    }

    #[test]
    fn the_default_configuration_is_what_the_layouts_default_to() {
        let c = MetatorConfig::default();
        assert_eq!(layout_params(&c), LayoutParams::default());
        assert_eq!(layouts(&c), (Kind::MasterStack, Kind::TILING.to_vec()));
        assert_eq!(start_mode(&c), Mode::Scrolling);
        assert_eq!(snap_settings(&c.stacking), SnapSettings::default());
        assert!(named_workspaces(&c.workspaces).is_empty());
    }

    #[test]
    fn layout_parameters_come_from_columns_and_layout() {
        let c = config(
            "[columns]\ndefault_width = 0.4\ngap = 3\ncentre = \"on-overflow\"\npresets = [0.25, 0.75]\n\
             [layout.master_stack]\nratio = 0.7\nmasters = 3\norientation = \"bottom\"\n\
             [layout.spiral]\nratio = 0.35\n",
        );
        let p = layout_params(&c);
        assert_eq!((p.default_width, p.gap, p.outer_gap), (0.4, 3.0, 8.0));
        assert_eq!(p.centre, Centre::OnOverflow);
        assert_eq!(p.presets.widths(), [0.25, 0.75]);
        assert_eq!(
            (p.master_ratio, p.masters, p.orientation),
            (0.7, 3, Orientation::Bottom)
        );
        assert_eq!(p.split_ratio, 0.35);
    }

    #[test]
    fn the_cycle_and_the_default_layout_keep_their_order() {
        let c = config("[layout]\ndefault = \"dwindle\"\ncycle = [\"grid\", \"dwindle\", \"columns\"]\n");
        // Scrolling columns are a mode, not a layout of the cycle.
        assert_eq!(layouts(&c), (Kind::Dwindle, vec![Kind::Grid, Kind::Dwindle]));
        // Tiling was the mode then, and the file chose dwindle for it.
        assert_eq!(start_mode(&c), Mode::Tiling);
    }

    #[test]
    fn stacking_and_workspaces_become_the_models_settings() {
        let c = config(
            "[stacking]\nsnap = false\nsnap_edge = 20\nsnap_corner = 0.4\nmagnet = 0\n\
             [[workspaces]]\nname = \"web\"\noutput = \"DP-1\"\nlayout = \"monocle\"\n\
             [[workspaces]]\nname = \"chat\"\n",
        );
        assert_eq!(
            snap_settings(&c.stacking),
            SnapSettings {
                enabled: false,
                edge: 20.0,
                corner: 0.4,
                magnet: 0
            }
        );
        assert_eq!(
            named_workspaces(&c.workspaces),
            [
                NamedWorkspace {
                    name: "web".into(),
                    output: Some("DP-1".into()),
                    layout: Some(Kind::Monocle)
                },
                NamedWorkspace {
                    name: "chat".into(),
                    output: None,
                    layout: None
                },
            ]
        );
    }

    #[test]
    fn every_layout_and_zone_name_survives_the_conversion() {
        for kind in victi_config::LayoutKind::ALL {
            let ours: Kind = kind.into();
            assert_eq!(ours.name(), kind.name());
            assert_eq!(victi_config::LayoutKind::from(ours), kind);
        }
        for (name, zone) in [
            ("left", victi_config::SnapZone::Left),
            ("right", victi_config::SnapZone::Right),
            ("top-left", victi_config::SnapZone::TopLeft),
            ("top-right", victi_config::SnapZone::TopRight),
            ("bottom-left", victi_config::SnapZone::BottomLeft),
            ("bottom-right", victi_config::SnapZone::BottomRight),
            ("maximize", victi_config::SnapZone::Maximize),
        ] {
            assert_eq!(Zone::from(zone).name(), name);
        }
    }

    #[test]
    fn the_state_file_is_the_configured_one_else_the_environment_s() {
        let c = config("[stacking]\nstate_file = \"/var/lib/victi/windows.json\"\n");
        assert_eq!(
            state_file(&c.stacking),
            Some(PathBuf::from("/var/lib/victi/windows.json"))
        );
    }
}
