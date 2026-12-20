use ember_host::pad::{Layout, Pads, Reading, SONY_VENDOR_ID, byte_axis};
use ember_platform::{GamepadAxis, GamepadButton};

pub mod buttons {
    pub const SELECT: u32 = 0x0001;
    pub const START: u32 = 0x0008;
    pub const UP: u32 = 0x0010;
    pub const RIGHT: u32 = 0x0020;
    pub const DOWN: u32 = 0x0040;
    pub const LEFT: u32 = 0x0080;
    pub const L: u32 = 0x0100;
    pub const R: u32 = 0x0200;
    pub const TRIANGLE: u32 = 0x1000;
    pub const CIRCLE: u32 = 0x2000;
    pub const CROSS: u32 = 0x4000;
    pub const SQUARE: u32 = 0x8000;
}

const BUTTONS: [(u32, GamepadButton); 12] = [
    (buttons::CROSS, GamepadButton::South),
    (buttons::CIRCLE, GamepadButton::East),
    (buttons::SQUARE, GamepadButton::West),
    (buttons::TRIANGLE, GamepadButton::North),
    (buttons::L, GamepadButton::LeftBumper),
    (buttons::R, GamepadButton::RightBumper),
    (buttons::SELECT, GamepadButton::Select),
    (buttons::START, GamepadButton::Start),
    (buttons::UP, GamepadButton::DpadUp),
    (buttons::DOWN, GamepadButton::DpadDown),
    (buttons::LEFT, GamepadButton::DpadLeft),
    (buttons::RIGHT, GamepadButton::DpadRight),
];

pub const PAD: u64 = 0;
pub const PAD_NAME: &str = "PSP";

static PSP: Layout = Layout {
    name: PAD_NAME,
    vendor_id: SONY_VENDOR_ID,
    product_id: 0,
    capabilities: 0,
    buttons: &BUTTONS,
    axes: &[GamepadAxis::LeftX, GamepadAxis::LeftY],
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pad {
    pub buttons: u32,
    pub stick: [u8; 2],
}

impl Pad {
    pub fn reading(&self) -> [Reading; 1] {
        let [x, y] = self.stick;
        [Reading::new(
            &PSP,
            self.buttons,
            &[byte_axis(x), -byte_axis(y)],
        )]
    }
}

pub type Controls = Pads<1>;

#[cfg(test)]
mod tests {
    use ember_platform::Event;

    use super::*;

    const REST: Pad = Pad {
        buttons: 0,
        stick: [128; 2],
    };

    fn scan(controls: &mut Controls, pad: Pad) -> Vec<Event> {
        let mut events = Vec::new();
        controls.events(&pad.reading(), |e| events.push(e));
        events
    }

    #[test]
    fn the_first_scan_connects_a_sony_pad() {
        let mut controls = Controls::default();
        let events = scan(&mut controls, REST);
        assert!(
            matches!(
                &events[..],
                [Event::GamepadConnected {
                    device: PAD,
                    vendor_id: 0x054c,
                    rumble: false,
                    ..
                }]
            ),
            "{events:?}"
        );
        assert!(scan(&mut controls, REST).is_empty());
    }

    #[test]
    fn buttons_report_changes_by_position() {
        let mut controls = Controls::default();
        scan(&mut controls, REST);
        let held = Pad {
            buttons: buttons::CROSS | buttons::R | buttons::START,
            ..REST
        };
        assert_eq!(
            scan(&mut controls, held),
            [
                Event::GamepadButton {
                    device: PAD,
                    button: GamepadButton::South,
                    pressed: true
                },
                Event::GamepadButton {
                    device: PAD,
                    button: GamepadButton::RightBumper,
                    pressed: true
                },
                Event::GamepadButton {
                    device: PAD,
                    button: GamepadButton::Start,
                    pressed: true
                },
            ]
        );
        assert!(scan(&mut controls, held).is_empty());
        assert_eq!(
            scan(
                &mut controls,
                Pad {
                    buttons: buttons::R | buttons::START,
                    ..REST
                }
            ),
            [Event::GamepadButton {
                device: PAD,
                button: GamepadButton::South,
                pressed: false
            }]
        );
    }

    #[test]
    fn the_stick_is_the_left_stick_with_y_up() {
        let mut controls = Controls::default();
        scan(&mut controls, REST);
        assert_eq!(
            scan(
                &mut controls,
                Pad {
                    buttons: 0,
                    stick: [255, 0]
                }
            ),
            [
                Event::GamepadAxis {
                    device: PAD,
                    axis: GamepadAxis::LeftX,
                    value: 1.0
                },
                Event::GamepadAxis {
                    device: PAD,
                    axis: GamepadAxis::LeftY,
                    value: 1.0
                },
            ]
        );
        assert_eq!(
            scan(
                &mut controls,
                Pad {
                    buttons: 0,
                    stick: [255, 128]
                }
            ),
            [Event::GamepadAxis {
                device: PAD,
                axis: GamepadAxis::LeftY,
                value: 0.0
            }]
        );
    }
}
