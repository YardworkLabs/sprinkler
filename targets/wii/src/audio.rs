pub const SAMPLE_RATE: u32 = 48_000;
pub const FRAMES: u32 = 1024;

#[cfg(libogc)]
pub use voice::Voice;

#[cfg(libogc)]
mod voice {
    use ember_host::audio::Sink;

    use super::{FRAMES, SAMPLE_RATE};
    use crate::sys;

    const STACK: usize = 64 * 1024;

    pub struct Voice(());

    impl Voice {
        pub fn open() -> Result<Voice, String> {
            // SAFETY: called once, from the main thread.
            let step = unsafe { sys::ewii_audio_open(SAMPLE_RATE, FRAMES) };
            if step != 0 {
                return Err(format!("the voice did not start (step {step})"));
            }
            Ok(Voice(()))
        }
    }

    impl Sink for Voice {
        fn describe(&self) -> String {
            format!("AESND at {SAMPLE_RATE} Hz, {FRAMES} frames a buffer")
        }

        fn stack_size(&self) -> Option<usize> {
            Some(STACK)
        }

        fn on_feed_thread(&mut self) {
            // SAFETY: changes the calling thread's own priority.
            unsafe { sys::ewii_audio_thread_priority() };
        }

        fn buffer(&mut self) -> Option<&mut [i16]> {
            // SAFETY: blocks until the voice has room; the buffer is the shim's and the voice does not read it
            // until ewii_audio_queue.
            let buffer = unsafe { sys::ewii_audio_next() };
            // SAFETY: a buffer of FRAMES stereo frames that only this thread writes until it is queued.
            (!buffer.is_null())
                .then(|| unsafe { std::slice::from_raw_parts_mut(buffer, FRAMES as usize * 2) })
        }

        fn hand(&mut self, _late: bool) -> bool {
            // SAFETY: hands over the buffer from ewii_audio_next.
            unsafe { sys::ewii_audio_queue() };
            true
        }

        fn finish(&mut self) -> String {
            // SAFETY: a plain read of the shim's counter.
            format!(", {} silent for want of a buffer", unsafe {
                sys::ewii_audio_starved()
            })
        }

        fn wake() {
            // SAFETY: wakes the audio thread, which then ends.
            unsafe { sys::ewii_audio_stop() };
        }
    }

    impl Drop for Voice {
        fn drop(&mut self) {
            // SAFETY: the audio thread has ended or never started, so nothing uses the voice.
            unsafe { sys::ewii_audio_close() };
        }
    }
}
