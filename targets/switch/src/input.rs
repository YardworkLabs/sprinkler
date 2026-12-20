use ember_core::Vec2;
use ember_host::pad::{Fingers, Layout, NINTENDO_VENDOR_ID, Pads, Reading};
use ember_platform::{Event, GamepadAxis, GamepadButton};

pub mod buttons {
    pub const A: u32 = 1 << 0;
    pub const B: u32 = 1 << 1;
    pub const X: u32 = 1 << 2;
    pub const Y: u32 = 1 << 3;
    pub const STICK_L: u32 = 1 << 4;
    pub const STICK_R: u32 = 1 << 5;
    pub const L: u32 = 1 << 6;
    pub const R: u32 = 1 << 7;
    pub const ZL: u32 = 1 << 8;
    pub const ZR: u32 = 1 << 9;
    pub const PLUS: u32 = 1 << 10;
    pub const MINUS: u32 = 1 << 11;
    pub const LEFT: u32 = 1 << 12;
    pub const UP: u32 = 1 << 13;
    pub const RIGHT: u32 = 1 << 14;
    pub const DOWN: u32 = 1 << 15;
    pub const LEFT_SL: u32 = 1 << 24;
    pub const LEFT_SR: u32 = 1 << 25;
    pub const RIGHT_SL: u32 = 1 << 26;
    pub const RIGHT_SR: u32 = 1 << 27;
}

const BUTTONS: [(u32, GamepadButton); 18] = [
    (buttons::B, GamepadButton::South),
    (buttons::A, GamepadButton::East),
    (buttons::Y, GamepadButton::West),
    (buttons::X, GamepadButton::North),
    (buttons::L, GamepadButton::LeftBumper),
    (buttons::R, GamepadButton::RightBumper),
    (buttons::MINUS, GamepadButton::Select),
    (buttons::PLUS, GamepadButton::Start),
    (buttons::STICK_L, GamepadButton::LeftStick),
    (buttons::STICK_R, GamepadButton::RightStick),
    (buttons::UP, GamepadButton::DpadUp),
    (buttons::DOWN, GamepadButton::DpadDown),
    (buttons::LEFT, GamepadButton::DpadLeft),
    (buttons::RIGHT, GamepadButton::DpadRight),
    (buttons::LEFT_SL, GamepadButton::Paddle1),
    (buttons::LEFT_SR, GamepadButton::Paddle2),
    (buttons::RIGHT_SL, GamepadButton::Paddle3),
    (buttons::RIGHT_SR, GamepadButton::Paddle4),
];

const AXES: [GamepadAxis; 6] = [
    GamepadAxis::LeftX,
    GamepadAxis::LeftY,
    GamepadAxis::RightX,
    GamepadAxis::RightY,
    GamepadAxis::LeftTrigger,
    GamepadAxis::RightTrigger,
];

const fn layout(name: &'static str) -> Layout {
    Layout {
        name,
        vendor_id: NINTENDO_VENDOR_ID,
        product_id: 0,
        capabilities: 0,
        buttons: &BUTTONS,
        axes: &AXES,
    }
}

static PRO: Layout = layout("Switch Pro Controller");
static HANDHELD: Layout = layout("Switch Handheld");
static JOY_DUAL: Layout = layout("Joy-Con Pair");
static JOY_LEFT: Layout = layout("Joy-Con (L)");
static JOY_RIGHT: Layout = layout("Joy-Con (R)");
static OTHER: Layout = layout("Nintendo Switch");

pub const PLAYERS: usize = 8;
const STICK_MAX: f32 = 32767.0;
const TOUCH_WIDTH: f32 = 1280.0;

const STYLE_FULL_KEY: u32 = 1 << 0;
const STYLE_HANDHELD: u32 = 1 << 1;
const STYLE_JOY_DUAL: u32 = 1 << 2;
const STYLE_JOY_LEFT: u32 = 1 << 3;
const STYLE_JOY_RIGHT: u32 = 1 << 4;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pad {
    pub buttons: u64,
    pub sticks: [i32; 4],
    pub style: u32,
}

impl Pad {
    fn reading(&self) -> Reading {
        let layout = match self.style {
            0 => return Reading::default(),
            STYLE_FULL_KEY => &PRO,
            STYLE_HANDHELD => &HANDHELD,
            STYLE_JOY_DUAL => &JOY_DUAL,
            STYLE_JOY_LEFT => &JOY_LEFT,
            STYLE_JOY_RIGHT => &JOY_RIGHT,
            _ => &OTHER,
        };
        let held = self.buttons as u32;
        let stick = |v: i32| (v as f32 / STICK_MAX).clamp(-1.0, 1.0);
        let trigger = |bit: u32| if held & bit != 0 { 1.0 } else { 0.0 };
        let [lx, ly, rx, ry] = self.sticks;
        Reading::new(
            layout,
            held,
            &[
                stick(lx),
                stick(ly),
                stick(rx),
                stick(ry),
                trigger(buttons::ZL),
                trigger(buttons::ZR),
            ],
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Finger {
    pub id: u32,
    pub x: u32,
    pub y: u32,
}

#[derive(Default)]
pub struct Controls {
    pads: Pads<PLAYERS>,
    fingers: Fingers,
    down: Vec<(u64, Vec2)>,
}

impl Controls {
    pub fn events(
        &mut self,
        pads: &[Pad; PLAYERS],
        fingers: &[Finger],
        window_width: u32,
        mut push: impl FnMut(Event),
    ) {
        self.pads.events(&pads.map(|pad| pad.reading()), &mut push);
        let scale = window_width as f32 / TOUCH_WIDTH;
        self.down.clear();
        self.down.extend(fingers.iter().map(|f| {
            (
                u64::from(f.id),
                Vec2::new(f.x as f32 * scale, f.y as f32 * scale),
            )
        }));
        self.fingers.events(&self.down, push);
    }
}

#[cfg(test)]
mod tests {
    use ember_platform::TouchPhase;

    use super::*;

    const PAD: u64 = 0;

    fn pads(first: Pad) -> [Pad; PLAYERS] {
        let mut pads = [Pad::default(); PLAYERS];
        pads[0] = first;
        pads
    }

    fn connected() -> Pad {
        Pad {
            style: STYLE_FULL_KEY,
            ..Pad::default()
        }
    }

    fn scan(controls: &mut Controls, pads: &[Pad; PLAYERS], fingers: &[Finger]) -> Vec<Event> {
        let mut events = Vec::new();
        controls.events(pads, fingers, 1280, |e| events.push(e));
        events
    }

    #[test]
    fn a_pad_connects_once_with_a_name_from_its_style() {
        let mut controls = Controls::default();
        assert!(scan(&mut controls, &pads(Pad::default()), &[]).is_empty());
        let events = scan(&mut controls, &pads(connected()), &[]);
        assert!(
            matches!(&events[..], [Event::GamepadConnected { device: PAD, name, vendor_id: 0x057e, rumble: false, .. }] if name == "Switch Pro Controller"),
            "{events:?}"
        );
        assert!(scan(&mut controls, &pads(connected()), &[]).is_empty());
    }

    #[test]
    fn each_player_is_its_own_device_and_disconnects() {
        let mut controls = Controls::default();
        let mut all = pads(connected());
        all[1] = Pad {
            style: STYLE_JOY_DUAL,
            buttons: u64::from(buttons::A),
            ..Pad::default()
        };
        let events = scan(&mut controls, &all, &[]);
        assert!(matches!(
            &events[0],
            Event::GamepadConnected { device: 0, .. }
        ));
        assert!(
            matches!(&events[1], Event::GamepadConnected { device: 1, name, .. } if name == "Joy-Con Pair")
        );
        assert_eq!(
            events[2],
            Event::GamepadButton {
                device: 1,
                button: GamepadButton::East,
                pressed: true
            }
        );
        assert_eq!(events.len(), 3);
        all[1] = Pad::default();
        assert_eq!(
            scan(&mut controls, &all, &[]),
            [Event::GamepadDisconnected { device: 1 }]
        );
        all[1] = Pad {
            style: STYLE_JOY_DUAL,
            ..Pad::default()
        };
        let again = scan(&mut controls, &all, &[]);
        assert!(
            matches!(&again[..], [Event::GamepadConnected { device: 1, .. }]),
            "{again:?}"
        );
        all[7] = connected();
        assert!(matches!(
            &scan(&mut controls, &all, &[])[..],
            [Event::GamepadConnected { device: 7, .. }]
        ));
    }

    #[test]
    fn a_style_change_reconnects_the_device() {
        let mut controls = Controls::default();
        scan(
            &mut controls,
            &pads(Pad {
                style: STYLE_HANDHELD,
                ..Pad::default()
            }),
            &[],
        );
        let events = scan(&mut controls, &pads(connected()), &[]);
        assert!(
            matches!(
                &events[..],
                [
                    Event::GamepadDisconnected { device: 0 },
                    Event::GamepadConnected { device: 0, .. }
                ]
            ),
            "{events:?}"
        );
    }

    #[test]
    fn face_buttons_map_by_position_and_triggers_are_axes() {
        let mut controls = Controls::default();
        scan(&mut controls, &pads(connected()), &[]);
        let held = Pad {
            buttons: u64::from(buttons::B | buttons::A | buttons::ZR | buttons::PLUS),
            ..connected()
        };
        assert_eq!(
            scan(&mut controls, &pads(held), &[]),
            [
                Event::GamepadButton {
                    device: PAD,
                    button: GamepadButton::South,
                    pressed: true
                },
                Event::GamepadButton {
                    device: PAD,
                    button: GamepadButton::East,
                    pressed: true
                },
                Event::GamepadButton {
                    device: PAD,
                    button: GamepadButton::Start,
                    pressed: true
                },
                Event::GamepadAxis {
                    device: PAD,
                    axis: GamepadAxis::RightTrigger,
                    value: 1.0
                },
            ]
        );
        assert!(scan(&mut controls, &pads(held), &[]).is_empty());
        assert_eq!(
            scan(
                &mut controls,
                &pads(Pad {
                    buttons: u64::from(buttons::A),
                    ..connected()
                }),
                &[]
            ),
            [
                Event::GamepadButton {
                    device: PAD,
                    button: GamepadButton::South,
                    pressed: false
                },
                Event::GamepadButton {
                    device: PAD,
                    button: GamepadButton::Start,
                    pressed: false
                },
                Event::GamepadAxis {
                    device: PAD,
                    axis: GamepadAxis::RightTrigger,
                    value: 0.0
                },
            ]
        );
    }

    #[test]
    fn sticks_are_axes_with_y_up() {
        let mut controls = Controls::default();
        scan(&mut controls, &pads(connected()), &[]);
        assert_eq!(
            scan(
                &mut controls,
                &pads(Pad {
                    sticks: [32767, 32767, 0, -40000],
                    ..connected()
                }),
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
    fn fingers_start_move_and_end_by_id_in_window_pixels() {
        let mut controls = Controls::default();
        let none = pads(Pad::default());
        let a = Finger {
            id: 3,
            x: 100,
            y: 200,
        };
        let b = Finger {
            id: 4,
            x: 1279,
            y: 719,
        };
        assert_eq!(
            scan(&mut controls, &none, &[a]),
            [Event::Touch {
                id: 3,
                phase: TouchPhase::Started,
                position: Vec2::new(100.0, 200.0)
            }]
        );
        assert!(scan(&mut controls, &none, &[a]).is_empty());
        let moved = Finger { x: 102, ..a };
        assert_eq!(
            scan(&mut controls, &none, &[moved, b]),
            [
                Event::Touch {
                    id: 3,
                    phase: TouchPhase::Moved,
                    position: Vec2::new(102.0, 200.0)
                },
                Event::Touch {
                    id: 4,
                    phase: TouchPhase::Started,
                    position: Vec2::new(1279.0, 719.0)
                },
            ]
        );
        assert_eq!(
            scan(&mut controls, &none, &[b]),
            [Event::Touch {
                id: 3,
                phase: TouchPhase::Ended,
                position: Vec2::new(102.0, 200.0)
            }]
        );
        let mut docked = Vec::new();
        Controls::default().events(&none, &[a], 1920, |e| docked.push(e));
        assert_eq!(
            docked[0],
            Event::Touch {
                id: 3,
                phase: TouchPhase::Started,
                position: Vec2::new(150.0, 300.0)
            }
        );
    }
}
