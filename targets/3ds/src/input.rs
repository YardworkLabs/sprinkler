use ember_abi::gamepad_flags;
use ember_core::Vec2;
use ember_host::pad::{Layout, NINTENDO_VENDOR_ID, Pads, Reading, Touch, digital_axis};
use ember_platform::{Event, GamepadAxis, GamepadButton};

pub mod keys {
    pub const A: u32 = 1 << 0;
    pub const B: u32 = 1 << 1;
    pub const SELECT: u32 = 1 << 2;
    pub const START: u32 = 1 << 3;
    pub const DRIGHT: u32 = 1 << 4;
    pub const DLEFT: u32 = 1 << 5;
    pub const DUP: u32 = 1 << 6;
    pub const DDOWN: u32 = 1 << 7;
    pub const R: u32 = 1 << 8;
    pub const L: u32 = 1 << 9;
    pub const X: u32 = 1 << 10;
    pub const Y: u32 = 1 << 11;
    pub const ZL: u32 = 1 << 14;
    pub const ZR: u32 = 1 << 15;
    pub const TOUCH: u32 = 1 << 20;
    pub const CSTICK_RIGHT: u32 = 1 << 24;
    pub const CSTICK_LEFT: u32 = 1 << 25;
    pub const CSTICK_UP: u32 = 1 << 26;
    pub const CSTICK_DOWN: u32 = 1 << 27;
}

const BUTTONS: [(u32, GamepadButton); 12] = [
    (keys::B, GamepadButton::South),
    (keys::A, GamepadButton::East),
    (keys::Y, GamepadButton::West),
    (keys::X, GamepadButton::North),
    (keys::L, GamepadButton::LeftBumper),
    (keys::R, GamepadButton::RightBumper),
    (keys::SELECT, GamepadButton::Select),
    (keys::START, GamepadButton::Start),
    (keys::DUP, GamepadButton::DpadUp),
    (keys::DDOWN, GamepadButton::DpadDown),
    (keys::DLEFT, GamepadButton::DpadLeft),
    (keys::DRIGHT, GamepadButton::DpadRight),
];

pub const PAD: u64 = 0;
pub const PAD_NAME: &str = "Nintendo 3DS";
pub(crate) const CIRCLE_RANGE: f32 = 156.0;
pub const TOUCH_ID: u64 = 0;
pub const TOUCH_OFFSET_X: f32 = 40.0;

static NINTENDO_3DS: Layout = Layout {
    name: PAD_NAME,
    vendor_id: NINTENDO_VENDOR_ID,
    product_id: 0,
    capabilities: gamepad_flags::TOUCHPAD,
    buttons: &BUTTONS,
    axes: &[
        GamepadAxis::LeftX,
        GamepadAxis::LeftY,
        GamepadAxis::RightX,
        GamepadAxis::RightY,
        GamepadAxis::LeftTrigger,
        GamepadAxis::RightTrigger,
    ],
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HidState {
    pub held: u32,
    pub circle: (i16, i16),
    pub touch: (u16, u16),
}

impl HidState {
    fn reading(&self) -> [Reading; 1] {
        let circle = |v: i16| (f32::from(v) / CIRCLE_RANGE).clamp(-1.0, 1.0);
        let held = self.held;
        [Reading::new(
            &NINTENDO_3DS,
            held,
            &[
                circle(self.circle.0),
                circle(self.circle.1),
                digital_axis(held, keys::CSTICK_RIGHT, keys::CSTICK_LEFT),
                digital_axis(held, keys::CSTICK_UP, keys::CSTICK_DOWN),
                digital_axis(held, keys::ZL, 0),
                digital_axis(held, keys::ZR, 0),
            ],
        )]
    }

    fn touch_position(&self) -> Option<Vec2> {
        (self.held & keys::TOUCH != 0).then(|| {
            Vec2::new(
                f32::from(self.touch.0) + TOUCH_OFFSET_X,
                f32::from(self.touch.1),
            )
        })
    }

    fn touchpad(&self) -> Option<(u16, u16)> {
        (self.held & keys::TOUCH != 0).then_some(self.touch)
    }
}

fn touchpad_event((x, y): (u16, u16), down: bool) -> Event {
    let unit = |px: u16, side: u32| (f32::from(px) + 0.5) / side as f32;
    Event::GamepadTouch {
        device: PAD,
        finger: 0,
        down,
        x: unit(x, crate::SECOND_WIDTH),
        y: unit(y, crate::SECOND_HEIGHT),
        pressure: if down { 1.0 } else { 0.0 },
    }
}

#[derive(Default)]
pub struct Hid {
    pads: Pads<1>,
    touch: Touch,
    touchpad: Option<(u16, u16)>,
    pointer: bool,
}

impl Hid {
    pub fn events(&mut self, now: HidState, pointer: bool, mut push: impl FnMut(Event)) {
        self.pads.events(&now.reading(), &mut push);
        let touchpad = now.touchpad();
        let was = std::mem::replace(&mut self.touchpad, touchpad);
        if was.is_none() {
            self.pointer = pointer;
        }
        match (was, touchpad) {
            (was, Some(at)) if was != Some(at) => push(touchpad_event(at, true)),
            (Some(at), None) => push(touchpad_event(at, false)),
            _ => {}
        }
        self.touch.events(
            TOUCH_ID,
            now.touch_position().filter(|_| self.pointer),
            push,
        );
    }
}

#[cfg(test)]
mod tests {
    use ember_platform::TouchPhase;

    use super::*;

    fn scan_with(hid: &mut Hid, state: HidState, pointer: bool) -> Vec<Event> {
        let mut events = Vec::new();
        hid.events(state, pointer, |e| events.push(e));
        events
    }

    fn scan(hid: &mut Hid, state: HidState) -> Vec<Event> {
        scan_with(hid, state, true)
    }

    fn pointer_only(events: Vec<Event>) -> Vec<Event> {
        events
            .into_iter()
            .filter(|e| matches!(e, Event::Touch { .. }))
            .collect()
    }

    fn touch(x: u16, y: u16) -> HidState {
        HidState {
            held: keys::TOUCH,
            touch: (x, y),
            ..Default::default()
        }
    }

    #[test]
    fn the_first_scan_connects_a_nintendo_pad_with_a_touchpad() {
        let mut hid = Hid::default();
        let events = scan(&mut hid, HidState::default());
        assert!(
            matches!(
                &events[..],
                [Event::GamepadConnected {
                    device: PAD,
                    vendor_id: 0x057e,
                    rumble: false,
                    capabilities: gamepad_flags::TOUCHPAD,
                    ..
                }]
            ),
            "{events:?}"
        );
        assert!(scan(&mut hid, HidState::default()).is_empty());
    }

    #[test]
    fn buttons_report_changes_by_position() {
        let mut hid = Hid::default();
        scan(&mut hid, HidState::default());
        let held = HidState {
            held: keys::A | keys::DUP,
            ..Default::default()
        };
        assert_eq!(
            scan(&mut hid, held),
            [
                Event::GamepadButton {
                    device: PAD,
                    button: GamepadButton::East,
                    pressed: true
                },
                Event::GamepadButton {
                    device: PAD,
                    button: GamepadButton::DpadUp,
                    pressed: true
                },
            ]
        );
        assert!(scan(&mut hid, held).is_empty());
        assert_eq!(
            scan(
                &mut hid,
                HidState {
                    held: keys::DUP,
                    ..Default::default()
                }
            ),
            [Event::GamepadButton {
                device: PAD,
                button: GamepadButton::East,
                pressed: false
            }]
        );
    }

    #[test]
    fn sticks_and_triggers_are_axes() {
        let mut hid = Hid::default();
        scan(&mut hid, HidState::default());
        let state = HidState {
            held: keys::ZR | keys::CSTICK_LEFT,
            circle: (78, -200),
            ..Default::default()
        };
        assert_eq!(
            scan(&mut hid, state),
            [
                Event::GamepadAxis {
                    device: PAD,
                    axis: GamepadAxis::LeftX,
                    value: 0.5
                },
                Event::GamepadAxis {
                    device: PAD,
                    axis: GamepadAxis::LeftY,
                    value: -1.0
                },
                Event::GamepadAxis {
                    device: PAD,
                    axis: GamepadAxis::RightX,
                    value: -1.0
                },
                Event::GamepadAxis {
                    device: PAD,
                    axis: GamepadAxis::RightTrigger,
                    value: 1.0
                },
            ]
        );
    }

    #[test]
    fn the_touch_screen_is_one_finger_under_the_top_screen() {
        let mut hid = Hid::default();
        scan(&mut hid, HidState::default());
        assert_eq!(
            pointer_only(scan(&mut hid, touch(10, 20))),
            [Event::Touch {
                id: TOUCH_ID,
                phase: TouchPhase::Started,
                position: Vec2::new(50.0, 20.0)
            }]
        );
        assert!(scan(&mut hid, touch(10, 20)).is_empty());
        assert_eq!(
            pointer_only(scan(&mut hid, touch(11, 20))),
            [Event::Touch {
                id: TOUCH_ID,
                phase: TouchPhase::Moved,
                position: Vec2::new(51.0, 20.0)
            }]
        );
        assert_eq!(
            pointer_only(scan(&mut hid, HidState::default())),
            [Event::Touch {
                id: TOUCH_ID,
                phase: TouchPhase::Ended,
                position: Vec2::new(51.0, 20.0)
            }]
        );
    }

    #[test]
    fn the_touch_screen_is_the_pads_touchpad() {
        let mut hid = Hid::default();
        scan_with(&mut hid, HidState::default(), false);
        let pad = |down, x: f32, y: f32| Event::GamepadTouch {
            device: PAD,
            finger: 0,
            down,
            x: x / 320.0,
            y: y / 240.0,
            pressure: if down { 1.0 } else { 0.0 },
        };
        assert_eq!(
            scan_with(&mut hid, touch(0, 239), false),
            [pad(true, 0.5, 239.5)]
        );
        assert!(scan_with(&mut hid, touch(0, 239), false).is_empty());
        assert_eq!(
            scan_with(&mut hid, touch(319, 0), false),
            [pad(true, 319.5, 0.5)]
        );
        assert_eq!(
            scan_with(&mut hid, HidState::default(), false),
            [pad(false, 319.5, 0.5)]
        );
    }

    #[test]
    fn a_pointer_touch_stays_a_pointer_until_it_lifts_when_the_second_screen_starts() {
        let mut hid = Hid::default();
        scan(&mut hid, HidState::default());
        scan(&mut hid, touch(10, 20));
        assert!(pointer_only(scan_with(&mut hid, touch(10, 20), false)).is_empty());
        assert_eq!(
            pointer_only(scan_with(&mut hid, touch(12, 20), false)),
            [Event::Touch {
                id: TOUCH_ID,
                phase: TouchPhase::Moved,
                position: Vec2::new(52.0, 20.0)
            }]
        );
        assert_eq!(
            pointer_only(scan_with(&mut hid, HidState::default(), false)),
            [Event::Touch {
                id: TOUCH_ID,
                phase: TouchPhase::Ended,
                position: Vec2::new(52.0, 20.0)
            }]
        );
        assert!(
            pointer_only(scan_with(&mut hid, touch(10, 20), false)).is_empty(),
            "the next touch reads the second screen"
        );
    }

    #[test]
    fn a_touchpad_touch_stays_off_the_pointer_until_it_lifts_when_the_second_screen_stops() {
        let mut hid = Hid::default();
        scan_with(&mut hid, HidState::default(), false);
        scan_with(&mut hid, touch(10, 20), false);
        assert!(pointer_only(scan(&mut hid, touch(12, 20))).is_empty());
        assert!(pointer_only(scan(&mut hid, HidState::default())).is_empty());
        assert_eq!(
            pointer_only(scan(&mut hid, touch(10, 20))),
            [Event::Touch {
                id: TOUCH_ID,
                phase: TouchPhase::Started,
                position: Vec2::new(50.0, 20.0)
            }]
        );
    }
}
