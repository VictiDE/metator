//! Configuration reloads as victi-config hands them over: random valid
//! `[columns]`, `[layout]`, `[stacking]` and `[[workspaces]]` tables, taken
//! the way the connection takes them (`metator::config`), in the middle of
//! random sequences; the invariants hold throughout (I-K1).

use metator::config;
use metator::model::Mode;
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use victi_config::{
    Centre, ColumnsConfig, LayoutConfig, LayoutKind, MasterStackConfig, MetatorConfig, Orientation, SpiralConfig,
    StackingConfig, WorkspaceConfig,
};

use super::arb::{self, Cfg, Step};
use super::config as test_config;
use super::harness::{Config, World};
use super::model::play;

fn layout_kind() -> impl Strategy<Value = LayoutKind> {
    prop::sample::select(LayoutKind::ALL.to_vec())
}

/// A configuration within victi-config's ranges.
fn metator_config() -> impl Strategy<Value = MetatorConfig> {
    (
        (
            0.1..=1.0f64,
            0.0..=32.0f64,
            0.0..=32.0f64,
            (
                prop_oneof![Just(Centre::Never), Just(Centre::Always), Just(Centre::OnOverflow)],
                any::<bool>(),
            ),
            prop::collection::vec(0.1..=1.0f64, 1..8),
        ),
        (
            layout_kind(),
            prop::sample::subsequence(LayoutKind::ALL.to_vec(), 1..=LayoutKind::ALL.len()).prop_shuffle(),
            0.1..=0.9f64,
            0..5u32,
            prop_oneof![
                Just(Orientation::Left),
                Just(Orientation::Top),
                Just(Orientation::Right),
                Just(Orientation::Bottom)
            ],
            0.1..=0.9f64,
        ),
        (any::<bool>(), 0..32u32, 0.05..=0.5f64, 0..32u32, any::<bool>()),
        prop::sample::subsequence(vec!["web", "mail", "code"], 0..=3),
        prop::collection::vec(
            (
                prop::option::of(prop::sample::select(arb::KEYS.to_vec())),
                prop::option::of(layout_kind()),
            ),
            3,
        ),
    )
        .prop_map(|(columns, layout, stacking, names, places)| {
            let (default_width, gap, outer_gap, (centre, centre_single), presets) = columns;
            let (default, cycle, ratio, masters, orientation, split) = layout;
            let (snap, snap_edge, snap_corner, magnet, remember) = stacking;
            MetatorConfig {
                columns: ColumnsConfig {
                    default_width,
                    gap: gap.round(),
                    outer_gap: outer_gap.round(),
                    centre,
                    centre_single,
                    height_presets: presets.clone(),
                    presets,
                },
                layout: LayoutConfig {
                    default,
                    cycle,
                    master_stack: MasterStackConfig {
                        ratio,
                        masters,
                        orientation,
                    },
                    spiral: SpiralConfig { ratio: split },
                    struts: Default::default(),
                },
                stacking: StackingConfig {
                    snap,
                    snap_edge,
                    snap_corner,
                    magnet,
                    remember,
                    ..StackingConfig::default()
                },
                workspaces: names
                    .into_iter()
                    .zip(places)
                    .map(|(name, (output, layout))| WorkspaceConfig {
                        name: name.to_owned(),
                        output: output.map(String::from),
                        layout,
                    })
                    .collect(),
                ..MetatorConfig::default()
            }
        })
}

/// A reload, as `Wm::apply_config` applies it.
fn reload(config: &MetatorConfig) -> Vec<Step> {
    let (default, cycle) = config::layouts(config);
    vec![
        Step::Config(Cfg::Params(config::layout_params(config))),
        Step::Config(Cfg::Layouts(default, cycle)),
        Step::Config(Cfg::Snap(config::snap_settings(&config.stacking))),
        Step::Config(Cfg::Named(config::named_workspaces(&config.workspaces))),
        Step::Config(Cfg::Remember(config.stacking.remember)),
    ]
}

proptest! {
    #![proptest_config(test_config(256))]

    /// I-K1: reloads (names that come and go, a cycle that changes, snap
    /// settings) at any point keep every invariant.
    #[test]
    fn reloads_keep_every_invariant(
        mode in prop_oneof![Just(Mode::Scrolling), Just(Mode::Stacking)],
        steps in arb::steps(40),
        configs in prop::collection::vec((metator_config(), 0..40usize), 1..4),
    ) {
        let mut world = World::new(Config { mode, ..Config::default() });
        for (i, step) in steps.iter().enumerate() {
            for (config, at) in &configs {
                if *at == i {
                    for step in reload(config) {
                        play(&mut world, &step).map_err(|e| TestCaseError::fail(format!("reload before step {i}: {e}")))?;
                    }
                }
            }
            play(&mut world, step).map_err(|e| TestCaseError::fail(format!("step {i}: {step:?}\n{e}")))?;
        }
    }
}
