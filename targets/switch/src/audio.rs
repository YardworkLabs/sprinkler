pub const FRAMES: usize = 512;

#[cfg(all(target_os = "horizon", target_arch = "aarch64"))]
pub use audout::Audout;

#[cfg(all(target_os = "horizon", target_arch = "aarch64"))]
mod audout {
    use ember_host::audio::{CHANNELS, Sink};

    use super::FRAMES;
    use crate::sys;

    pub struct Audout {
        pub sample_rate: u32,
        pcm: Vec<i16>,
        late: u32,
    }

    impl Audout {
        pub fn open() -> Result<Audout, String> {
            let (mut sample_rate, mut channels) = (0, 0);
            // SAFETY: plain audout calls that fill the two numbers.
            let result = unsafe { sys::esw_audio_open(&mut sample_rate, &mut channels) };
            if result == 0 && channels == CHANNELS as u32 && sample_rate != 0 {
                return Ok(Audout {
                    sample_rate,
                    pcm: vec![0; FRAMES * CHANNELS],
                    late: 0,
                });
            }
            if result == 0 {
                // SAFETY: opened above, used by no one.
                unsafe { sys::esw_audio_close() };
            }
            Err(format!(
                "no audout ({result:#x}, {channels} channels at {sample_rate} Hz)"
            ))
        }
    }

    impl Sink for Audout {
        fn describe(&self) -> String {
            format!(
                "audout at {} Hz, {FRAMES} frames a buffer",
                self.sample_rate
            )
        }

        fn buffer(&mut self) -> Option<&mut [i16]> {
            Some(&mut self.pcm)
        }

        fn hand(&mut self, late: bool) -> bool {
            self.late += u32::from(late);
            // SAFETY: `pcm` holds FRAMES stereo frames; the shim copies them before it returns, and
            // blocks until audout gives a buffer back.
            let result =
                unsafe { sys::esw_audio_output(self.pcm.as_ptr(), (self.pcm.len() * 2) as u32) };
            if result != 0 {
                log::error!("audio: audout failed ({result:#x}), so the game is silent from here");
            }
            result == 0
        }

        fn finish(&mut self) -> String {
            format!(", {} handed over late", self.late)
        }
    }

    impl Drop for Audout {
        fn drop(&mut self) {
            // SAFETY: audout is open, and the feed thread that owned it has stopped handing buffers.
            unsafe { sys::esw_audio_close() };
        }
    }
}
