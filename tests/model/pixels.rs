//! Tiles on the physical pixel grid of fractional outputs (`metator::grid`):
//! from the exact scale limen says (`limen_output_v1.scale`, in 120ths),
//! every tile edge, and so every gap, is a whole device pixel.

use metator::geom::IRect;
use metator::layout::{Kind, LayoutParams};
use metator::model::{Command, Input, Mode, Model, OutputId};

use super::{add, command, rect};

/// An output of 1536 × 864 logical at x 1920 (the right of a 1080p one),
/// with a bar of 30 at the top (off every fractional grid), at `scale`.
fn scaled(scale: u32) -> Model {
    let mut model = Model::new(Mode::Scrolling, LayoutParams::default());
    let geometry = IRect::new(1920, 0, 1536, 864);
    model.apply(Input::OutputAdded {
        id: OutputId(1),
        key: "DP-2".into(),
        area: IRect::new(1920, 30, 1536, 834),
    });
    model.apply(Input::OutputGeometry {
        id: OutputId(1),
        rect: geometry,
    });
    model.apply(Input::OutputScale { id: OutputId(1), scale });
    model
}

fn whole(v: i32, origin: i32, scale: u32) -> bool {
    (i64::from(v - origin) * i64::from(scale)) % 120 == 0
}

fn on_grid(r: IRect, scale: u32) -> bool {
    whole(r.x, 1920, scale) && whole(r.right(), 1920, scale) && whole(r.y, 0, scale) && whole(r.bottom(), 0, scale)
}

#[test]
fn columns_lie_on_whole_pixels_at_1_25_and_1_5() {
    for scale in [150, 180] {
        let mut model = scaled(scale);
        for n in 1..=3 {
            add(&mut model, n);
        }
        let t = model.targets();
        let mut tiles: Vec<IRect> = (1..=3).map(|n| rect(&t, n)).collect();
        for r in &tiles {
            assert!(on_grid(*r, scale), "scale {scale}: {r:?}");
            assert!(
                r.y >= 30 && r.bottom() <= 864,
                "scale {scale}: {r:?} leaves the usable area"
            );
        }
        tiles.sort();
        let gaps: Vec<i32> = tiles.windows(2).map(|p| p[1].x - p[0].right()).collect();
        // The gap of 8 is a whole number of steps at both (4 and 2).
        assert_eq!(gaps, [8, 8], "scale {scale}: {tiles:?}");
    }
}

#[test]
fn every_list_layout_lies_on_whole_pixels() {
    for scale in [150, 180, 160, 132] {
        for kind in [
            Kind::MasterStack,
            Kind::Grid,
            Kind::Spiral,
            Kind::Dwindle,
            Kind::Monocle,
        ] {
            let mut model = scaled(scale);
            for n in 1..=5 {
                add(&mut model, n);
            }
            command(&mut model, Command::SetLayout(kind));
            let t = model.targets();
            for n in 1..=5 {
                let r = rect(&t, n);
                assert!(on_grid(r, scale), "{kind:?} at {scale}: window {n} {r:?}");
                assert!(
                    r.x >= 1920 && r.right() <= 1920 + 1536 && r.y >= 30 && r.bottom() <= 864,
                    "{kind:?} at {scale}: window {n} {r:?} leaves the usable area"
                );
            }
        }
    }
}

/// At an integer scale every logical pixel is a whole device pixel: the
/// tiles are what they always were.
#[test]
fn integer_scales_change_nothing() {
    let mut plain = scaled(120);
    let mut double = scaled(240);
    for n in 1..=3 {
        add(&mut plain, n);
        add(&mut double, n);
    }
    let (a, b) = (plain.targets(), double.targets());
    for n in 1..=3 {
        assert_eq!(rect(&a, n), rect(&b, n));
    }
}
