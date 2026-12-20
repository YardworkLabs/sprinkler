use ember_core::Vec2;
use ember_host::pad::{Layout, NINTENDO_VENDOR_ID, Pads, Reading};
use ember_platform::{Event, GamepadAxis, GamepadButton};

use crate::sys::{PAD_GAMECUBE, PAD_WII_REMOTE, Pad};

pub mod wpad {
    pub const TWO: u32 = 0x0001;
    pub const ONE: u32 = 0x0002;
    pub const B: u32 = 0x0004;
    pub const A: u32 = 0x0008;
    pub const MINUS: u32 = 0x0010;
    pub const HOME: u32 = 0x0080;
    pub const LEFT: u32 = 0x0100;
    pub const RIGHT: u32 = 0x0200;
    pub const DOWN: u32 = 0x0400;
    pub const UP: u32 = 0x0800;
    pub const PLUS: u32 = 0x1000;
    pub const NUNCHUK_Z: u32 = 0x0001 << 16;
    pub const NUNCHUK_C: u32 = 0x0002 << 16;
    pub const CLASSIC_UP: u32 = 0x0001 << 16;
    pub const CLASSIC_LEFT: u32 = 0x0002 << 16;
    pub const CLASSIC_ZR: u32 = 0x0004 << 16;
    pub const CLASSIC_X: u32 = 0x0008 << 16;
    pub const CLASSIC_A: u32 = 0x0010 << 16;
    pub const CLASSIC_Y: u32 = 0x0020 << 16;
    pub const CLASSIC_B: u32 = 0x0040 << 16;
    pub const CLASSIC_ZL: u32 = 0x0080 << 16;
    pub const CLASSIC_R: u32 = 0x0200 << 16;
    pub const CLASSIC_PLUS: u32 = 0x0400 << 16;
    pub const CLASSIC_HOME: u32 = 0x0800 << 16;
    pub const CLASSIC_MINUS: u32 = 0x1000 << 16;
    pub const CLASSIC_L: u32 = 0x2000 << 16;
    pub const CLASSIC_DOWN: u32 = 0x4000 << 16;
    pub const CLASSIC_RIGHT: u32 = 0x8000 << 16;
    pub const EXP_NUNCHUK: u8 = 1;
    pub const EXP_CLASSIC: u8 = 2;
}

pub mod gamecube {
    pub const LEFT: u32 = 0x0001;
    pub const RIGHT: u32 = 0x0002;
    pub const DOWN: u32 = 0x0004;
    pub const UP: u32 = 0x0008;
    pub const Z: u32 = 0x0010;
    pub const R: u32 = 0x0020;
    pub const L: u32 = 0x0040;
    pub const A: u32 = 0x0100;
    pub const B: u32 = 0x0200;
    pub const X: u32 = 0x0400;
    pub const Y: u32 = 0x0800;
    pub const START: u32 = 0x1000;
}

const WII_REMOTE: [(u32, GamepadButton); 11] = [
    (wpad::A, GamepadButton::South),
    (wpad::B, GamepadButton::East),
    (wpad::ONE, GamepadButton::West),
    (wpad::TWO, GamepadButton::North),
    (wpad::MINUS, GamepadButton::Select),
    (wpad::PLUS, GamepadButton::Start),
    (wpad::HOME, GamepadButton::Guide),
    (wpad::UP, GamepadButton::DpadUp),
    (wpad::DOWN, GamepadButton::DpadDown),
    (wpad::LEFT, GamepadButton::DpadLeft),
    (wpad::RIGHT, GamepadButton::DpadRight),
];

const WII_REMOTE_AND_NUNCHUK: [(u32, GamepadButton); 13] = [
    (wpad::A, GamepadButton::South),
    (wpad::B, GamepadButton::East),
    (wpad::ONE, GamepadButton::West),
    (wpad::TWO, GamepadButton::North),
    (wpad::MINUS, GamepadButton::Select),
    (wpad::PLUS, GamepadButton::Start),
    (wpad::HOME, GamepadButton::Guide),
    (wpad::UP, GamepadButton::DpadUp),
    (wpad::DOWN, GamepadButton::DpadDown),
    (wpad::LEFT, GamepadButton::DpadLeft),
    (wpad::RIGHT, GamepadButton::DpadRight),
    (wpad::NUNCHUK_C, GamepadButton::LeftBumper),
    (wpad::NUNCHUK_Z, GamepadButton::LeftTrigger),
];

const CLASSIC: [(u32, GamepadButton); 15] = [
    (wpad::CLASSIC_B, GamepadButton::South),
    (wpad::CLASSIC_A, GamepadButton::East),
    (wpad::CLASSIC_Y, GamepadButton::West),
    (wpad::CLASSIC_X, GamepadButton::North),
    (wpad::CLASSIC_ZL, GamepadButton::LeftBumper),
    (wpad::CLASSIC_ZR, GamepadButton::RightBumper),
    (wpad::CLASSIC_L, GamepadButton::LeftTrigger),
    (wpad::CLASSIC_R, GamepadButton::RightTrigger),
    (wpad::CLASSIC_MINUS, GamepadButton::Select),
    (wpad::CLASSIC_PLUS, GamepadButton::Start),
    (wpad::CLASSIC_HOME, GamepadButton::Guide),
    (wpad::CLASSIC_UP, GamepadButton::DpadUp),
    (wpad::CLASSIC_DOWN, GamepadButton::DpadDown),
    (wpad::CLASSIC_LEFT, GamepadButton::DpadLeft),
    (wpad::CLASSIC_RIGHT, GamepadButton::DpadRight),
];

const GAMECUBE: [(u32, GamepadButton); 12] = [
    (gamecube::A, GamepadButton::South),
    (gamecube::B, GamepadButton::West),
    (gamecube::X, GamepadButton::East),
    (gamecube::Y, GamepadButton::North),
    (gamecube::Z, GamepadButton::RightBumper),
    (gamecube::L, GamepadButton::LeftTrigger),
    (gamecube::R, GamepadButton::RightTrigger),
    (gamecube::START, GamepadButton::Start),
    (gamecube::UP, GamepadButton::DpadUp),
    (gamecube::DOWN, GamepadButton::DpadDown),
    (gamecube::LEFT, GamepadButton::DpadLeft),
    (gamecube::RIGHT, GamepadButton::DpadRight),
];

const WII_REMOTE_PRODUCT_ID: u32 = 0x0306;

const AXES: [GamepadAxis; 6] = [
    GamepadAxis::LeftX,
    GamepadAxis::LeftY,
    GamepadAxis::RightX,
    GamepadAxis::RightY,
    GamepadAxis::LeftTrigger,
    GamepadAxis::RightTrigger,
];

const fn layout(
    name: &'static str,
    product_id: u32,
    buttons: &'static [(u32, GamepadButton)],
) -> Layout {
    Layout {
        name,
        vendor_id: NINTENDO_VENDOR_ID,
        product_id,
        capabilities: 0,
        buttons,
        axes: &AXES,
    }
}

static REMOTE_LAYOUT: Layout = layout("Wii Remote", WII_REMOTE_PRODUCT_ID, &WII_REMOTE);
static NUNCHUK_LAYOUT: Layout = layout(
    "Wii Remote and Nunchuk",
    WII_REMOTE_PRODUCT_ID,
    &WII_REMOTE_AND_NUNCHUK,
);
static CLASSIC_LAYOUT: Layout = layout("Classic Controller", WII_REMOTE_PRODUCT_ID, &CLASSIC);
static GAMECUBE_LAYOUT: Layout = layout("GameCube Controller", 0, &GAMECUBE);

fn identity(pad: &Pad) -> Option<&'static Layout> {
    match (pad.kind, pad.expansion) {
        (PAD_WII_REMOTE, wpad::EXP_NUNCHUK) => Some(&NUNCHUK_LAYOUT),
        (PAD_WII_REMOTE, wpad::EXP_CLASSIC) => Some(&CLASSIC_LAYOUT),
        (PAD_WII_REMOTE, _) => Some(&REMOTE_LAYOUT),
        (PAD_GAMECUBE, _) => Some(&GAMECUBE_LAYOUT),
        _ => None,
    }
}

fn axes(pad: &Pad) -> [f32; 6] {
    let [lx, ly, rx, ry] = pad.sticks;
    let [lt, rt] = pad.triggers;
    let held = |expansion: u8, bit: u32| {
        pad.kind == PAD_WII_REMOTE && pad.expansion == expansion && pad.buttons & bit != 0
    };
    let lt = if held(wpad::EXP_NUNCHUK, wpad::NUNCHUK_Z) || held(wpad::EXP_CLASSIC, wpad::CLASSIC_L)
    {
        1.0
    } else {
        lt
    };
    let rt = if held(wpad::EXP_CLASSIC, wpad::CLASSIC_R) {
        1.0
    } else {
        rt
    };
    [lx, ly, rx, ry, lt, rt]
}

fn reading(pad: &Pad) -> Reading {
    identity(pad).map_or_else(Reading::default, |layout| {
        Reading::new(layout, pad.buttons, &axes(pad))
    })
}

#[derive(Default)]
pub struct Controls {
    pads: Pads<8>,
    pointer: Option<[f32; 2]>,
}

impl Controls {
    pub fn events(&mut self, pads: [Pad; 8], mut push: impl FnMut(Event)) {
        self.pads.events(&pads.each_ref().map(reading), &mut push);
        let pointer = pads
            .iter()
            .find(|pad| pad.kind == PAD_WII_REMOTE && pad.ir_valid != 0)
            .map(|pad| pad.ir);
        match (std::mem::replace(&mut self.pointer, pointer), pointer) {
            (None, Some([x, y])) => {
                push(Event::PointerEntered);
                push(Event::PointerMoved(Vec2::new(x, y)));
            }
            (Some(was), Some([x, y])) if was != [x, y] => {
                push(Event::PointerMoved(Vec2::new(x, y)))
            }
            (Some(_), None) => push(Event::PointerLeft),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(controls: &mut Controls, pads: [Pad; 8]) -> Vec<Event> {
        let mut events = Vec::new();
        controls.events(pads, |e| events.push(e));
        events
    }

    fn remote(buttons: u32, expansion: u8) -> Pad {
        Pad {
            kind: PAD_WII_REMOTE,
            expansion,
            buttons,
            ..Pad::default()
        }
    }

    fn only(index: usize, pad: Pad) -> [Pad; 8] {
        let mut pads = [Pad::default(); 8];
        pads[index] = pad;
        pads
    }

    #[test]
    fn a_wii_remote_connects_and_reports_its_buttons() {
        let mut controls = Controls::default();
        let events = scan(&mut controls, only(0, remote(0, 0)));
        assert!(
            matches!(
                &events[..],
                [Event::GamepadConnected {
                    device: 0,
                    vendor_id: 0x057e,
                    product_id: 0x0306,
                    ..
                }]
            ),
            "{events:?}"
        );
        assert_eq!(
            scan(&mut controls, only(0, remote(wpad::A | wpad::PLUS, 0))),
            [
                Event::GamepadButton {
                    device: 0,
                    button: GamepadButton::South,
                    pressed: true
                },
                Event::GamepadButton {
                    device: 0,
                    button: GamepadButton::Start,
                    pressed: true
                }
            ]
        );
        assert!(scan(&mut controls, only(0, remote(wpad::A | wpad::PLUS, 0))).is_empty());
        assert_eq!(
            scan(&mut controls, only(0, remote(wpad::PLUS, 0))),
            [Event::GamepadButton {
                device: 0,
                button: GamepadButton::South,
                pressed: false
            }]
        );
        assert_eq!(
            scan(&mut controls, [Pad::default(); 8]),
            [Event::GamepadDisconnected { device: 0 }]
        );
    }

    #[test]
    fn an_extension_reconnects_the_remote_under_its_name() {
        let mut controls = Controls::default();
        scan(&mut controls, only(1, remote(wpad::A, 0)));
        let events = scan(
            &mut controls,
            only(
                1,
                Pad {
                    sticks: [0.5, -1.0, 0.0, 0.0],
                    ..remote(wpad::NUNCHUK_Z, wpad::EXP_NUNCHUK)
                },
            ),
        );
        assert!(
            matches!(&events[0], Event::GamepadDisconnected { device: 1 }),
            "{events:?}"
        );
        assert!(
            matches!(&events[1], Event::GamepadConnected { device: 1, name, .. } if name == "Wii Remote and Nunchuk"),
            "{events:?}"
        );
        assert_eq!(
            &events[2..],
            [
                Event::GamepadButton {
                    device: 1,
                    button: GamepadButton::LeftTrigger,
                    pressed: true
                },
                Event::GamepadAxis {
                    device: 1,
                    axis: GamepadAxis::LeftX,
                    value: 0.5
                },
                Event::GamepadAxis {
                    device: 1,
                    axis: GamepadAxis::LeftY,
                    value: -1.0
                },
                Event::GamepadAxis {
                    device: 1,
                    axis: GamepadAxis::LeftTrigger,
                    value: 1.0
                },
            ],
            "the reconnected pad starts with nothing held; Z also moves the trigger axis"
        );
    }

    #[test]
    fn classic_and_gamecube_buttons_go_by_position() {
        let mut controls = Controls::default();
        let mut pads = [Pad::default(); 8];
        pads[2] = remote(wpad::CLASSIC_B | wpad::CLASSIC_A, wpad::EXP_CLASSIC);
        pads[4] = Pad {
            kind: PAD_GAMECUBE,
            buttons: gamecube::B | gamecube::Z,
            triggers: [0.25, 0.0],
            ..Pad::default()
        };
        let events = scan(&mut controls, pads);
        let pressed: Vec<_> = events
            .iter()
            .filter_map(|e| {
                if let Event::GamepadButton { device, button, .. } = e {
                    Some((*device, *button))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            pressed,
            [
                (2, GamepadButton::South),
                (2, GamepadButton::East),
                (4, GamepadButton::West),
                (4, GamepadButton::RightBumper)
            ]
        );
        assert!(events.contains(&Event::GamepadAxis {
            device: 4,
            axis: GamepadAxis::LeftTrigger,
            value: 0.25
        }));
    }

    #[test]
    fn a_classic_controller_pro_moves_its_trigger_axes_with_its_digital_l_and_r() {
        let mut controls = Controls::default();
        let events = scan(
            &mut controls,
            only(
                0,
                remote(wpad::CLASSIC_L | wpad::CLASSIC_R, wpad::EXP_CLASSIC),
            ),
        );
        assert!(
            events.contains(&Event::GamepadAxis {
                device: 0,
                axis: GamepadAxis::LeftTrigger,
                value: 1.0
            }),
            "{events:?}"
        );
        assert!(
            events.contains(&Event::GamepadAxis {
                device: 0,
                axis: GamepadAxis::RightTrigger,
                value: 1.0
            }),
            "{events:?}"
        );
    }

    #[test]
    fn the_first_remote_on_screen_is_the_pointer() {
        let mut controls = Controls::default();
        let pointing = Pad {
            ir_valid: 1,
            ir: [320.0, 240.0],
            ..remote(0, 0)
        };
        let events = scan(&mut controls, only(0, pointing));
        assert_eq!(
            &events[1..],
            [
                Event::PointerEntered,
                Event::PointerMoved(Vec2::new(320.0, 240.0))
            ]
        );
        assert!(scan(&mut controls, only(0, pointing)).is_empty());
        let moved = Pad {
            ir: [100.0, 50.0],
            ..pointing
        };
        assert_eq!(
            scan(&mut controls, only(0, moved)),
            [Event::PointerMoved(Vec2::new(100.0, 50.0))]
        );
        assert_eq!(
            scan(&mut controls, only(0, remote(0, 0))),
            [Event::PointerLeft]
        );
        assert!(scan(&mut controls, only(0, remote(0, 0))).is_empty());
    }
}
