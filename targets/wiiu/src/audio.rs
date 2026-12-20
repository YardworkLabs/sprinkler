pub const SAMPLE_RATE: u32 = 48_000;
pub const RING: u32 = 4096;
pub const BLOCK: usize = 256;
pub const AHEAD: u64 = 2048;

pub fn split(samples: &[i16], left: &mut [i16], right: &mut [i16]) {
    for ((frame, l), r) in samples.as_chunks::<2>().0.iter().zip(left).zip(right) {
        [*l, *r] = *frame;
    }
}

#[derive(Debug)]
pub struct Cursor {
    place: u32,
    pub played: u64,
    pub written: u64,
}

impl Cursor {
    pub fn new(place: u32) -> Self {
        Self {
            place,
            played: u64::from(place),
            written: u64::from(place),
        }
    }

    pub fn advance(&mut self, place: u32) -> bool {
        self.played += u64::from(place.wrapping_sub(self.place) % RING);
        self.place = place;
        let late = self.played > self.written;
        if late {
            self.written = self.played;
        }
        late
    }

    pub fn wants(&self) -> bool {
        self.written - self.played < AHEAD
    }
}

#[cfg(target_arch = "powerpc")]
pub use voices::Voices;

#[cfg(target_arch = "powerpc")]
mod voices {
    use std::time::Duration;

    use ember_host::audio::Sink;

    use super::{AHEAD, BLOCK, Cursor, SAMPLE_RATE, split};
    use crate::sys;

    const POLL: Duration = Duration::from_micros(2_500);

    pub struct Voices {
        cursor: Cursor,
        block: Vec<i16>,
        left: Vec<i16>,
        right: Vec<i16>,
        late: u32,
    }

    impl Voices {
        pub fn open() -> Result<Voices, String> {
            if !sys::audio_open() {
                return Err("AX gave no voices".into());
            }
            Ok(Voices {
                cursor: Cursor::new(sys::audio_position()),
                block: vec![0; BLOCK * 2],
                left: vec![0; BLOCK],
                right: vec![0; BLOCK],
                late: 0,
            })
        }
    }

    impl Sink for Voices {
        fn describe(&self) -> String {
            format!("two AX voices at {SAMPLE_RATE} Hz, {AHEAD} frames written ahead")
        }

        fn on_feed_thread(&mut self) {
            sys::audio_thread_priority();
            self.cursor = Cursor::new(sys::audio_position());
        }

        fn buffer(&mut self) -> Option<&mut [i16]> {
            loop {
                if self.cursor.advance(sys::audio_position()) {
                    self.late += 1;
                }
                if self.cursor.wants() {
                    return Some(&mut self.block);
                }
                std::thread::sleep(POLL);
            }
        }

        fn hand(&mut self, _late: bool) -> bool {
            split(&self.block, &mut self.left, &mut self.right);
            sys::audio_write(self.cursor.written, &self.left, &self.right);
            self.cursor.written += BLOCK as u64;
            true
        }

        fn finish(&mut self) -> String {
            format!(", voices caught up {} times", self.late)
        }
    }

    impl Drop for Voices {
        fn drop(&mut self) {
            sys::audio_close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaved_samples_split_into_two_runs() {
        let (mut left, mut right) = ([7; 3], [7; 3]);
        split(&[0, 32767, -32767, 16383, -8191, 0], &mut left, &mut right);
        assert_eq!((left, right), ([0, -32767, -8191], [32767, 16383, 0]));
    }

    #[test]
    fn the_cursor_counts_laps_and_notices_the_voices_catching_up() {
        let mut cursor = Cursor::new(100);
        assert!(cursor.wants());
        cursor.written += AHEAD;
        assert!(!cursor.wants());
        assert!(!cursor.advance(1000));
        assert!(cursor.wants());
        cursor.written = 5000;
        assert!(!cursor.advance(500));
        assert_eq!(cursor.played, u64::from(RING) + 500);
        assert!(cursor.advance(2000));
        assert_eq!(
            (cursor.played, cursor.written),
            (u64::from(RING) + 2000, u64::from(RING) + 2000)
        );
    }
}
