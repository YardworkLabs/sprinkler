use ember_core::Vec2;
use ember_host::pad::{Fingers, Layout, Pads, Reading, SONY_VENDOR_ID, byte_axis};
use ember_platform::{Event, GamepadAxis, GamepadButton};

pub mod buttons {
    pub const SELECT: u32 = 0x0001;
    pub const L3: u32 = 0x0002;
    pub const R3: u32 = 0x0004;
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

const BUTTONS: [(u32, GamepadButton); 14] = [
    (buttons::CROSS, GamepadButton::South),
    (buttons::CIRCLE, GamepadButton::East),
    (buttons::SQUARE, GamepadButton::West),
    (buttons::TRIANGLE, GamepadButton::North),
    (buttons::L, GamepadButton::LeftBumper),
    (buttons::R, GamepadButton::RightBumper),
    (buttons::SELECT, GamepadButton::Select),
    (buttons::START, GamepadButton::Start),
    (buttons::L3, GamepadButton::LeftStick),
    (buttons::R3, GamepadButton::RightStick),
    (buttons::UP, GamepadButton::DpadUp),
    (buttons::DOWN, GamepadButton::DpadDown),
    (buttons::LEFT, GamepadButton::DpadLeft),
    (buttons::RIGHT, GamepadButton::DpadRight),
];

pub const PAD: u64 = 0;
pub const PAD_NAME: &str = "PS Vita";
const TOUCH_SCALE: f32 = 0.5;

static VITA: Layout = Layout {
    name: PAD_NAME,
    vendor_id: SONY_VENDOR_ID,
    product_id: 0,
    capabilities: 0,
    buttons: &BUTTONS,
    axes: &[
        GamepadAxis::LeftX,
        GamepadAxis::LeftY,
        GamepadAxis::RightX,
        GamepadAxis::RightY,
    ],
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pad {
    pub buttons: u32,
    pub sticks: [u8; 4],
}

impl Pad {
    fn reading(&self) -> [Reading; 1] {
        let [lx, ly, rx, ry] = self.sticks;
        [Reading::new(
            &VITA,
            self.buttons,
            &[byte_axis(lx), -byte_axis(ly), byte_axis(rx), -byte_axis(ry)],
        )]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Finger {
    pub id: u8,
    pub x: i16,
    pub y: i16,
}

impl Finger {
    fn touch(self) -> (u64, Vec2) {
        (
            u64::from(self.id),
            Vec2::new(
                f32::from(self.x) * TOUCH_SCALE,
                f32::from(self.y) * TOUCH_SCALE,
            ),
        )
    }
}

#[derive(Default)]
pub struct Controls {
    pads: Pads<1>,
    fingers: Fingers,
    touches: Vec<(u64, Vec2)>,
}

impl Controls {
    pub fn events(&mut self, pad: Pad, fingers: &[Finger], mut push: impl FnMut(Event)) {
        self.pads.events(&pad.reading(), &mut push);
        self.touches.clear();
        self.touches.extend(fingers.iter().map(|f| f.touch()));
        self.fingers.events(&self.touches, push);
    }
}

#[cfg(test)]
mod tests {
    use ember_platform::TouchPhase;

    use super::*;

    const REST: Pad = Pad {
        buttons: 0,
        sticks: [128; 4],
    };

    fn scan(controls: &mut Controls, pad: Pad, fingers: &[Finger]) -> Vec<Event> {
        let mut events = Vec::new();
        controls.events(pad, fingers, |e| events.push(e));
        events
    }

    #[test]
    fn the_first_scan_connects_a_sony_pad() {
        let mut controls = Controls::default();
        let events = scan(&mut controls, REST, &[]);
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
        assert!(scan(&mut controls, REST, &[]).is_empty());
    }

    #[test]
    fn buttons_report_changes_by_position() {
        let mut controls = Controls::default();
        scan(&mut controls, REST, &[]);
        let held = Pad {
            buttons: buttons::CROSS | buttons::L,
            ..REST
        };
        assert_eq!(
            scan(&mut controls, held, &[]),
            [
                Event::GamepadButton {
                    device: PAD,
                    button: GamepadButton::South,
                    pressed: true
                },
                Event::GamepadButton {
                    device: PAD,
                    button: GamepadButton::LeftBumper,
                    pressed: true
                },
            ]
        );
        assert!(scan(&mut controls, held, &[]).is_empty());
        assert_eq!(
            scan(
                &mut controls,
                Pad {
                    buttons: buttons::L,
                    ..REST
                },
                &[]
            ),
            [Event::GamepadButton {
                device: PAD,
                button: GamepadButton::South,
                pressed: false
            }]
        );
    }

    #[test]
    fn sticks_are_axes_with_y_up() {
        let mut controls = Controls::default();
        scan(&mut controls, REST, &[]);
        assert_eq!(
            scan(
                &mut controls,
                Pad {
                    buttons: 0,
                    sticks: [255, 0, 128, 255]
                },
                &[]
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
                Event::GamepadAxis {
                    device: PAD,
                    axis: GamepadAxis::RightY,
                    value: -1.0
                },
            ]
        );
    }

    #[test]
    fn fingers_start_move_and_end_by_id_in_screen_pixels() {
        let mut controls = Controls::default();
        scan(&mut controls, REST, &[]);
        let a = Finger {
            id: 3,
            x: 100,
            y: 200,
        };
        let b = Finger {
            id: 4,
            x: 1918,
            y: 1086,
        };
        assert_eq!(
            scan(&mut controls, REST, &[a]),
            [Event::Touch {
                id: 3,
                phase: TouchPhase::Started,
                position: Vec2::new(50.0, 100.0)
            }]
        );
        assert!(scan(&mut controls, REST, &[a]).is_empty());
        let moved = Finger { x: 102, ..a };
        assert_eq!(
            scan(&mut controls, REST, &[moved, b]),
            [
                Event::Touch {
                    id: 3,
                    phase: TouchPhase::Moved,
                    position: Vec2::new(51.0, 100.0)
                },
                Event::Touch {
                    id: 4,
                    phase: TouchPhase::Started,
                    position: Vec2::new(959.0, 543.0)
                },
            ]
        );
        assert_eq!(
            scan(&mut controls, REST, &[b]),
            [Event::Touch {
                id: 3,
                phase: TouchPhase::Ended,
                position: Vec2::new(51.0, 100.0)
            }]
        );
    }
}
