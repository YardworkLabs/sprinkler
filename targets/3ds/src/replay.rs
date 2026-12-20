use std::ops::Range;

use crate::input::{CIRCLE_RANGE, HidState, keys};

const PATH: &str = "sdmc:/3ds/ember-input.txt";

#[derive(Debug, Default)]
pub struct Replay {
    presses: Vec<Press>,
    frame: u64,
}

#[derive(Debug)]
struct Press {
    frames: Range<u64>,
    names: String,
    held: u32,
    circle: (Option<i16>, Option<i16>),
}

impl Replay {
    pub fn load() -> Replay {
        let Ok(script) = std::fs::read_to_string(PATH) else {
            return Replay::default();
        };
        if let Err(e) = std::fs::remove_file(PATH) {
            log::warn!("{PATH}: not deleted, so it replays at the next start too: {e}");
        }
        match Replay::parse(&script) {
            Ok(replay) => {
                log::info!(
                    "input: replaying {} press(es) from {PATH}",
                    replay.presses.len()
                );
                replay
            }
            Err(e) => {
                log::warn!("{PATH}: {e}");
                Replay::default()
            }
        }
    }

    fn parse(script: &str) -> Result<Replay, String> {
        let press = |line: &str| {
            let bad = || format!("'{line}' is not FRAME BUTTON[+BUTTON...] [FRAMES]");
            let mut words = line.split_whitespace();
            let start: u64 = words.next().and_then(|w| w.parse().ok()).ok_or_else(bad)?;
            let names = words.next().ok_or_else(bad)?;
            let length: u64 = words
                .next()
                .map_or(Ok(9), |w| w.parse().map_err(|_| bad()))?;
            if length == 0 || words.next().is_some() {
                return Err(bad());
            }
            let mut press = Press {
                frames: start..start.saturating_add(length),
                names: names.into(),
                held: 0,
                circle: (None, None),
            };
            let full = CIRCLE_RANGE as i16;
            for name in names.split('+') {
                match name {
                    "cup" => press.circle.1 = Some(full),
                    "cdown" => press.circle.1 = Some(-full),
                    "cleft" => press.circle.0 = Some(-full),
                    "cright" => press.circle.0 = Some(full),
                    _ => {
                        press.held |=
                            button(name).ok_or_else(|| format!("no button '{name}' in '{line}'"))?
                    }
                }
            }
            Ok(press)
        };
        let presses = script
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(press)
            .collect::<Result<_, _>>()?;
        Ok(Replay { presses, frame: 0 })
    }

    pub fn apply(&mut self, mut state: HidState) -> HidState {
        let frame = self.frame;
        self.frame += 1;
        for press in self.presses.iter().filter(|p| p.frames.contains(&frame)) {
            if press.frames.start == frame {
                log::info!(
                    "input: frame {frame}: {} for {} frames",
                    press.names,
                    press.frames.end - frame
                );
            }
            state.held |= press.held;
            if let Some(x) = press.circle.0 {
                state.circle.0 = x;
            }
            if let Some(y) = press.circle.1 {
                state.circle.1 = y;
            }
        }
        state
    }
}

fn button(name: &str) -> Option<u32> {
    Some(match name {
        "a" => keys::A,
        "b" => keys::B,
        "x" => keys::X,
        "y" => keys::Y,
        "l" => keys::L,
        "r" => keys::R,
        "zl" => keys::ZL,
        "zr" => keys::ZR,
        "start" => keys::START,
        "select" => keys::SELECT,
        "up" => keys::DUP,
        "down" => keys::DDOWN,
        "left" => keys::DLEFT,
        "right" => keys::DRIGHT,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn states(script: &str, real: HidState, frames: usize) -> Vec<HidState> {
        let mut replay = Replay::parse(script).unwrap();
        (0..frames).map(|_| replay.apply(real)).collect()
    }

    #[test]
    fn a_replay_holds_its_buttons_for_their_frames() {
        let at = states(
            "10 a+start 2\n\n12 cup\n",
            HidState {
                held: keys::B,
                ..Default::default()
            },
            22,
        );
        assert_eq!(
            at[9],
            HidState {
                held: keys::B,
                ..Default::default()
            }
        );
        assert_eq!(
            at[10],
            HidState {
                held: keys::B | keys::A | keys::START,
                ..Default::default()
            }
        );
        assert_eq!(at[11].held, keys::B | keys::A | keys::START);
        assert_eq!(
            at[12],
            HidState {
                held: keys::B,
                circle: (0, 156),
                ..Default::default()
            }
        );
        assert_eq!(at[20].circle, (0, 156));
        assert_eq!(
            at[21],
            HidState {
                held: keys::B,
                ..Default::default()
            }
        );
    }

    #[test]
    fn a_circle_press_sets_only_its_own_axes() {
        let at = states(
            "1 cup 2\n2 cleft 2\n",
            HidState {
                circle: (40, -30),
                ..Default::default()
            },
            4,
        );
        assert_eq!(
            at.iter().map(|s| s.circle).collect::<Vec<_>>(),
            [(40, -30), (40, 156), (-156, 156), (-156, -30)]
        );
    }

    #[test]
    fn a_replay_rejects_unknown_buttons_and_bad_lines() {
        assert!(Replay::parse("10 a").is_ok());
        assert_eq!(
            Replay::parse(&format!("{} a 9", u64::MAX - 1))
                .unwrap()
                .presses[0]
                .frames,
            u64::MAX - 1..u64::MAX,
            "held to the end"
        );
        assert!(Replay::parse("10 home").unwrap_err().contains("home"));
        for bad in ["a 10", "10", "10 a 0", "10 a 2 3"] {
            assert!(Replay::parse(bad).is_err(), "{bad}");
        }
    }
}
