use ember_core::Vec2;
use ember_host::pad::{Layout, NINTENDO_VENDOR_ID, Pads, Reading, Touch};
use ember_platform::{Event, GamepadAxis, GamepadButton};

pub mod vpad {
    pub const A: u32 = 0x8000;
    pub const B: u32 = 0x4000;
    pub const X: u32 = 0x2000;
    pub const Y: u32 = 0x1000;
    pub const LEFT: u32 = 0x0800;
    pub const RIGHT: u32 = 0x0400;
    pub const UP: u32 = 0x0200;
    pub const DOWN: u32 = 0x0100;
    pub const ZL: u32 = 0x0080;
    pub const ZR: u32 = 0x0040;
    pub const L: u32 = 0x0020;
    pub const R: u32 = 0x0010;
    pub const PLUS: u32 = 0x0008;
    pub const MINUS: u32 = 0x0004;
    pub const STICK_R: u32 = 0x0002_0000;
    pub const STICK_L: u32 = 0x0004_0000;
}

mod pro {
    pub const UP: u32 = 0x0001;
    pub const LEFT: u32 = 0x0002;
    pub const ZR: u32 = 0x0004;
    pub const X: u32 = 0x0008;
    pub const A: u32 = 0x0010;
    pub const Y: u32 = 0x0020;
    pub const B: u32 = 0x0040;
    pub const ZL: u32 = 0x0080;
    pub const R: u32 = 0x0200;
    pub const PLUS: u32 = 0x0400;
    pub const MINUS: u32 = 0x1000;
    pub const L: u32 = 0x2000;
    pub const DOWN: u32 = 0x4000;
    pub const RIGHT: u32 = 0x8000;
    pub const STICK_R: u32 = 0x0001_0000;
    pub const STICK_L: u32 = 0x0002_0000;
}

mod remote {
    pub const LEFT: u32 = 0x0001;
    pub const RIGHT: u32 = 0x0002;
    pub const DOWN: u32 = 0x0004;
    pub const UP: u32 = 0x0008;
    pub const PLUS: u32 = 0x0010;
    pub const TWO: u32 = 0x0100;
    pub const ONE: u32 = 0x0200;
    pub const B: u32 = 0x0400;
    pub const A: u32 = 0x0800;
    pub const MINUS: u32 = 0x1000;
}

pub const NONE: u8 = 0;
pub const GAMEPAD: u8 = 1;
pub const PRO: u8 = 2;
pub const CLASSIC: u8 = 3;
pub const REMOTE: u8 = 4;

const GAMEPAD_BUTTONS: [(u32, GamepadButton); 14] = [
    (vpad::B, GamepadButton::South),
    (vpad::A, GamepadButton::East),
    (vpad::Y, GamepadButton::West),
    (vpad::X, GamepadButton::North),
    (vpad::L, GamepadButton::LeftBumper),
    (vpad::R, GamepadButton::RightBumper),
    (vpad::MINUS, GamepadButton::Select),
    (vpad::PLUS, GamepadButton::Start),
    (vpad::STICK_L, GamepadButton::LeftStick),
    (vpad::STICK_R, GamepadButton::RightStick),
    (vpad::UP, GamepadButton::DpadUp),
    (vpad::DOWN, GamepadButton::DpadDown),
    (vpad::LEFT, GamepadButton::DpadLeft),
    (vpad::RIGHT, GamepadButton::DpadRight),
];

const PRO_BUTTONS: [(u32, GamepadButton); 14] = [
    (pro::B, GamepadButton::South),
    (pro::A, GamepadButton::East),
    (pro::Y, GamepadButton::West),
    (pro::X, GamepadButton::North),
    (pro::L, GamepadButton::LeftBumper),
    (pro::R, GamepadButton::RightBumper),
    (pro::MINUS, GamepadButton::Select),
    (pro::PLUS, GamepadButton::Start),
    (pro::UP, GamepadButton::DpadUp),
    (pro::DOWN, GamepadButton::DpadDown),
    (pro::LEFT, GamepadButton::DpadLeft),
    (pro::RIGHT, GamepadButton::DpadRight),
    (pro::STICK_L, GamepadButton::LeftStick),
    (pro::STICK_R, GamepadButton::RightStick),
];

const REMOTE_BUTTONS: [(u32, GamepadButton); 10] = [
    (remote::A, GamepadButton::South),
    (remote::B, GamepadButton::East),
    (remote::ONE, GamepadButton::West),
    (remote::TWO, GamepadButton::North),
    (remote::MINUS, GamepadButton::Select),
    (remote::PLUS, GamepadButton::Start),
    (remote::UP, GamepadButton::DpadUp),
    (remote::DOWN, GamepadButton::DpadDown),
    (remote::LEFT, GamepadButton::DpadLeft),
    (remote::RIGHT, GamepadButton::DpadRight),
];

const TRIGGERS_AND_STICKS: [GamepadAxis; 6] = [
    GamepadAxis::LeftTrigger,
    GamepadAxis::RightTrigger,
    GamepadAxis::LeftX,
    GamepadAxis::LeftY,
    GamepadAxis::RightX,
    GamepadAxis::RightY,
];
const STICKS: [GamepadAxis; 4] = [
    GamepadAxis::LeftX,
    GamepadAxis::LeftY,
    GamepadAxis::RightX,
    GamepadAxis::RightY,
];

const fn layout(
    name: &'static str,
    buttons: &'static [(u32, GamepadButton)],
    axes: &'static [GamepadAxis],
) -> Layout {
    Layout {
        name,
        vendor_id: NINTENDO_VENDOR_ID,
        product_id: 0,
        capabilities: 0,
        buttons,
        axes,
    }
}

static GAMEPAD_LAYOUT: Layout = layout("Wii U GamePad", &GAMEPAD_BUTTONS, &TRIGGERS_AND_STICKS);
static PRO_LAYOUT: Layout = layout("Wii U Pro Controller", &PRO_BUTTONS, &TRIGGERS_AND_STICKS);
static CLASSIC_LAYOUT: Layout = layout(
    "Classic Controller",
    PRO_BUTTONS.split_at(12).0,
    &TRIGGERS_AND_STICKS,
);
static REMOTE_LAYOUT: Layout = layout("Wii Remote", &REMOTE_BUTTONS, &STICKS);

pub const TOUCH_SIZE: Vec2 = Vec2::new(1280.0, 720.0);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pad {
    pub kind: u8,
    pub buttons: u32,
    pub sticks: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Input {
    pub pads: [Pad; 5],
    pub touched: u8,
    pub touch: [u16; 2],
}

impl Pad {
    fn reading(&self) -> Reading {
        let trigger = |bit: u32| if self.buttons & bit != 0 { 1.0 } else { 0.0 };
        let [lx, ly, rx, ry] = self.sticks;
        match self.kind {
            NONE => Reading::default(),
            GAMEPAD => Reading::new(
                &GAMEPAD_LAYOUT,
                self.buttons,
                &[trigger(vpad::ZL), trigger(vpad::ZR), lx, ly, rx, ry],
            ),
            PRO => Reading::new(
                &PRO_LAYOUT,
                self.buttons,
                &[trigger(pro::ZL), trigger(pro::ZR), lx, ly, rx, ry],
            ),
            CLASSIC => Reading::new(
                &CLASSIC_LAYOUT,
                self.buttons,
                &[trigger(pro::ZL), trigger(pro::ZR), lx, ly, rx, ry],
            ),
            _ => Reading::new(&REMOTE_LAYOUT, self.buttons, &self.sticks),
        }
    }
}

#[derive(Default)]
pub struct Controls {
    pads: Pads<5>,
    touch: Touch,
}

impl Controls {
    pub fn events(&mut self, input: &Input, scale: Vec2, mut push: impl FnMut(Event)) {
        self.pads
            .events(&input.pads.each_ref().map(Pad::reading), &mut push);
        let touch = (input.touched != 0).then(|| {
            Vec2::new(
                f32::from(input.touch[0]) * scale.x,
                f32::from(input.touch[1]) * scale.y,
            )
        });
        self.touch.events(0, touch, push);
    }
}

#[cfg(test)]
mod tests {
    use ember_platform::TouchPhase;

    use super::*;

    fn events(controls: &mut Controls, input: &Input) -> Vec<Event> {
        let mut out = Vec::new();
        controls.events(input, Vec2::new(1.5, 1.5), |e| out.push(e));
        out
    }

    #[test]
    fn pads_connect_press_by_position_and_disconnect() {
        let mut controls = Controls::default();
        let mut input = Input::default();
        input.pads[0] = Pad {
            kind: GAMEPAD,
            buttons: vpad::B,
            sticks: [0.5, 0.0, 0.0, 0.0],
        };
        input.pads[2] = Pad {
            kind: PRO,
            buttons: pro::A,
            ..Pad::default()
        };
        let first = events(&mut controls, &input);
        assert!(
            matches!(&first[0], Event::GamepadConnected { device: 0, name, .. } if name == "Wii U GamePad")
        );
        assert!(first.contains(&Event::GamepadButton {
            device: 0,
            button: GamepadButton::South,
            pressed: true
        }));
        assert!(first.contains(&Event::GamepadAxis {
            device: 0,
            axis: GamepadAxis::LeftX,
            value: 0.5
        }));
        assert!(first.contains(&Event::GamepadButton {
            device: 2,
            button: GamepadButton::East,
            pressed: true
        }));
        assert!(
            events(&mut controls, &input).is_empty(),
            "no change, no events"
        );
        input.pads[2].kind = NONE;
        input.pads[0].buttons = 0;
        let later = events(&mut controls, &input);
        assert_eq!(
            later,
            [
                Event::GamepadButton {
                    device: 0,
                    button: GamepadButton::South,
                    pressed: false
                },
                Event::GamepadDisconnected { device: 2 }
            ]
        );
    }

    #[test]
    fn a_classic_controller_has_no_stick_clicks() {
        let mut controls = Controls::default();
        let mut input = Input::default();
        input.pads[1] = Pad {
            kind: CLASSIC,
            buttons: pro::STICK_L | pro::STICK_R | pro::B,
            ..Pad::default()
        };
        let first = events(&mut controls, &input);
        assert_eq!(
            first[1..],
            [Event::GamepadButton {
                device: 1,
                button: GamepadButton::South,
                pressed: true
            }]
        );
    }

    fn apply(state: &mut ember_core::input::Input, event: Event) {
        match event {
            Event::GamepadConnected {
                device,
                name,
                rumble,
                ..
            } => {
                state.gamepad_connected(device, &name, rumble);
            }
            Event::GamepadDisconnected { device } => {
                state.gamepad_disconnected(device);
            }
            Event::GamepadButton {
                device,
                button,
                pressed,
            } => state.gamepad_button(device, button, pressed),
            Event::GamepadAxis {
                device,
                axis,
                value,
            } => state.gamepad_axis(device, axis, value),
            _ => {}
        }
    }

    #[test]
    fn zl_and_zr_reach_the_engine_as_full_triggers() {
        let mut controls = Controls::default();
        let mut state = ember_core::input::Input::default();
        let mut input = Input::default();
        input.pads[0] = Pad {
            kind: GAMEPAD,
            buttons: vpad::ZL,
            ..Pad::default()
        };
        input.pads[1] = Pad {
            kind: PRO,
            buttons: pro::ZR,
            ..Pad::default()
        };
        input.pads[2] = Pad {
            kind: CLASSIC,
            buttons: pro::ZL | pro::ZR,
            ..Pad::default()
        };
        for event in events(&mut controls, &input) {
            apply(&mut state, event);
        }
        let held = |state: &ember_core::input::Input, slot, button: GamepadButton| {
            state.gamepad_state(slot).down & button.bit() != 0
        };
        let gamepad = state.gamepad_state(0);
        assert_eq!((gamepad.left_trigger, gamepad.right_trigger), (1.0, 0.0));
        assert!(held(&state, 0, GamepadButton::LeftTrigger));
        assert!(!held(&state, 0, GamepadButton::RightTrigger));
        assert_eq!(state.gamepad_state(1).right_trigger, 1.0);
        assert!(held(&state, 1, GamepadButton::RightTrigger));
        let classic = state.gamepad_state(2);
        assert_eq!((classic.left_trigger, classic.right_trigger), (1.0, 1.0));
        input.pads[0].buttons = 0;
        for event in events(&mut controls, &input) {
            apply(&mut state, event);
        }
        assert_eq!(state.gamepad_state(0).left_trigger, 0.0);
        assert!(!held(&state, 0, GamepadButton::LeftTrigger));
    }

    #[test]
    fn the_touch_screen_is_one_touch_in_window_pixels() {
        let mut controls = Controls::default();
        let mut input = Input {
            touched: 1,
            touch: [100, 200],
            ..Input::default()
        };
        let start = events(&mut controls, &input);
        assert_eq!(
            start,
            [Event::Touch {
                id: 0,
                phase: TouchPhase::Started,
                position: Vec2::new(150.0, 300.0)
            }]
        );
        input.touched = 0;
        assert_eq!(
            events(&mut controls, &input),
            [Event::Touch {
                id: 0,
                phase: TouchPhase::Ended,
                position: Vec2::new(150.0, 300.0)
            }]
        );
    }
}
