use ember_core::Vec2;
use ember_platform::{Event, GamepadAxis, GamepadButton, TouchPhase};

pub const MAX_AXES: usize = 6;
pub const NINTENDO_VENDOR_ID: u32 = 0x057e;
pub const SONY_VENDOR_ID: u32 = 0x054c;

#[derive(Debug, PartialEq, Eq)]
pub struct Layout {
    pub name: &'static str,
    pub vendor_id: u32,
    pub product_id: u32,
    pub capabilities: u32,
    pub buttons: &'static [(u32, GamepadButton)],
    pub axes: &'static [GamepadAxis],
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reading {
    pub layout: Option<&'static Layout>,
    pub buttons: u32,
    pub axes: [f32; MAX_AXES],
}

impl Reading {
    pub fn new(layout: &'static Layout, buttons: u32, axes: &[f32]) -> Reading {
        assert!(
            axes.len() == layout.axes.len() && axes.len() <= MAX_AXES,
            "{} reads {} axes, not {}",
            layout.name,
            layout.axes.len(),
            axes.len()
        );
        let mut reading = Reading {
            layout: Some(layout),
            buttons,
            axes: [0.0; MAX_AXES],
        };
        reading.axes[..axes.len()].copy_from_slice(axes);
        reading
    }
}

pub fn byte_axis(value: u8) -> f32 {
    ((f32::from(value) - 128.0) / 127.0).clamp(-1.0, 1.0)
}

pub fn digital_axis(buttons: u32, plus: u32, minus: u32) -> f32 {
    f32::from(u8::from(buttons & plus != 0)) - f32::from(u8::from(buttons & minus != 0))
}

pub struct Pads<const N: usize> {
    previous: [Reading; N],
}

impl<const N: usize> Default for Pads<N> {
    fn default() -> Self {
        Pads {
            previous: [Reading::default(); N],
        }
    }
}

impl<const N: usize> Pads<N> {
    pub fn events(&mut self, now: &[Reading; N], mut push: impl FnMut(Event)) {
        for (device, (pad, before)) in (0u64..).zip(now.iter().zip(&mut self.previous)) {
            if pad.layout != before.layout {
                if before.layout.is_some() {
                    push(Event::GamepadDisconnected { device });
                }
                if let Some(layout) = pad.layout {
                    let name = layout.name.into();
                    push(Event::GamepadConnected {
                        device,
                        name,
                        rumble: false,
                        capabilities: layout.capabilities,
                        vendor_id: layout.vendor_id,
                        product_id: layout.product_id,
                    });
                }
                *before = Reading {
                    layout: pad.layout,
                    ..Reading::default()
                };
            }
            let Some(layout) = pad.layout else { continue };
            let changed = before.buttons ^ pad.buttons;
            for &(bit, button) in layout.buttons {
                if changed & bit != 0 {
                    push(Event::GamepadButton {
                        device,
                        button,
                        pressed: pad.buttons & bit != 0,
                    });
                }
            }
            for ((&axis, &value), &was) in layout.axes.iter().zip(&pad.axes).zip(&before.axes) {
                if value != was {
                    push(Event::GamepadAxis {
                        device,
                        axis,
                        value,
                    });
                }
            }
            *before = *pad;
        }
    }
}

#[derive(Default)]
pub struct Touch {
    at: Option<Vec2>,
}

impl Touch {
    pub fn events(&mut self, id: u64, now: Option<Vec2>, mut push: impl FnMut(Event)) {
        match (std::mem::replace(&mut self.at, now), now) {
            (None, Some(position)) => push(Event::Touch {
                id,
                phase: TouchPhase::Started,
                position,
            }),
            (Some(was), Some(position)) if was != position => push(Event::Touch {
                id,
                phase: TouchPhase::Moved,
                position,
            }),
            (Some(position), None) => push(Event::Touch {
                id,
                phase: TouchPhase::Ended,
                position,
            }),
            _ => {}
        }
    }
}

#[derive(Default)]
pub struct Fingers {
    down: Vec<(u64, Vec2)>,
}

impl Fingers {
    pub fn events(&mut self, now: &[(u64, Vec2)], mut push: impl FnMut(Event)) {
        for &(id, position) in &self.down {
            if !now.iter().any(|&(other, _)| other == id) {
                push(Event::Touch {
                    id,
                    phase: TouchPhase::Ended,
                    position,
                });
            }
        }
        for &(id, position) in now {
            let phase = match self.down.iter().find(|&&(other, _)| other == id) {
                None => TouchPhase::Started,
                Some(&(_, was)) if was != position => TouchPhase::Moved,
                Some(_) => continue,
            };
            push(Event::Touch {
                id,
                phase,
                position,
            });
        }
        self.down.clear();
        self.down.extend_from_slice(now);
    }
}
