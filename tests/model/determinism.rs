//! Same inputs in, same targets out.

use metator::geom::{IRect, Size};
use metator::layout::{Direction, Horizontal, LayoutParams, Message};
use metator::model::{Command, Input, Mode, Model, OutputId, Vertical};

use super::w;

fn script() -> Vec<Input> {
    let mut inputs = vec![
        Input::OutputAdded {
            id: OutputId(1),
            key: "DP-1".into(),
            area: IRect::new(0, 32, 2560, 1408),
        },
        Input::OutputAdded {
            id: OutputId(2),
            key: "HDMI-A-1".into(),
            area: IRect::new(2560, 0, 1920, 1080),
        },
    ];
    for n in 1..=5 {
        inputs.push(Input::WindowAdded { id: w(n) });
    }
    inputs.extend([
        Input::WindowResized {
            id: w(2),
            size: Size::new(1200, 900),
        },
        Input::Command(Command::Focus(Direction::Left)),
        Input::Command(Command::Layout(Message::ConsumeIntoColumn(Horizontal::Left))),
        Input::Command(Command::ToggleMode),
        Input::Command(Command::ToggleFloating),
        Input::Command(Command::SwitchWorkspace(Vertical::Down)),
        Input::WindowAdded { id: w(6) },
        Input::Command(Command::ToggleMode),
        Input::Params(LayoutParams {
            default_width: 0.4,
            gap: 12.0,
            outer_gap: 4.0,
            ..LayoutParams::default()
        }),
        Input::WindowClosed { id: w(3) },
        Input::Command(Command::SwitchWorkspace(Vertical::Up)),
        Input::OutputRemoved { id: OutputId(2) },
        Input::Command(Command::MoveColumn(Horizontal::Right)),
        Input::WindowClosed { id: w(6) },
    ]);
    inputs
}

#[test]
fn the_same_inputs_give_the_same_targets() {
    let mut a = Model::new(Mode::Scrolling, LayoutParams::default());
    let mut b = Model::new(Mode::Scrolling, LayoutParams::default());
    for input in script() {
        a.apply(input.clone());
        b.apply(input);
        let targets = a.targets();
        assert_eq!(targets, b.targets());
        // Asking again without new input changes nothing.
        assert_eq!(targets, a.targets());
        assert_eq!(a.take_effects(), b.take_effects());
    }
}
