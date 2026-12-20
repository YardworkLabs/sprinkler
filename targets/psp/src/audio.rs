pub const SAMPLE_RATE: u32 = 44_100;
pub const FRAMES: u32 = 1024;

#[cfg(psp)]
pub use channel::Channel;

#[cfg(psp)]
mod channel {
    use std::time::Duration;

    use ember_host::audio::{Ring, Sink, buffer_length};

    use super::{FRAMES, SAMPLE_RATE};
    use crate::sys;

    const STACK: usize = 64 * 1024;

    pub struct Channel {
        channel: i32,
        ring: Ring,
        late: u32,
        refused: u32,
    }

    impl Channel {
        pub fn open() -> Result<Channel, String> {
            // SAFETY: a plain sceAudio call.
            let channel = unsafe { sys::ep_audio_open(FRAMES as i32) };
            if channel < 0 {
                return Err(format!("no output channel ({channel:#x})"));
            }
            Ok(Channel {
                channel,
                ring: Ring::new(FRAMES as usize),
                late: 0,
                refused: 0,
            })
        }
    }

    impl Sink for Channel {
        fn describe(&self) -> String {
            format!("sceAudio at {SAMPLE_RATE} Hz, {FRAMES} frames a buffer")
        }

        fn stack_size(&self) -> Option<usize> {
            Some(STACK)
        }

        fn on_feed_thread(&mut self) {
            sys::stack_paint();
            // SAFETY: changes the calling thread's own priority.
            unsafe { sys::ep_audio_thread_priority() };
        }

        fn buffer(&mut self) -> Option<&mut [i16]> {
            Some(self.ring.next_buffer())
        }

        fn hand(&mut self, late: bool) -> bool {
            self.late += u32::from(late);
            // SAFETY: the ring's current buffer holds FRAMES stereo frames and outlives the call, which blocks
            // until the channel has taken them; the channel is not released before it has played them.
            let status = unsafe { sys::ep_audio_output(self.channel, self.ring.last_buffer()) };
            if status < 0 {
                if self.refused == 0 {
                    log::warn!("audio: the channel refused a buffer ({status:#x})");
                }
                self.refused += 1;
                std::thread::sleep(buffer_length(FRAMES as usize, SAMPLE_RATE));
            } else if late {
                std::thread::sleep(Duration::from_millis(1));
            }
            true
        }

        fn finish(&mut self) -> String {
            let (size, used) = sys::stack_use();
            format!(
                ", {} handed over late, {} refused; stack {} of {} KiB used",
                self.late,
                self.refused,
                used / 1024,
                size / 1024
            )
        }
    }

    impl Drop for Channel {
        fn drop(&mut self) {
            // SAFETY: the channel is open and nothing else uses it; the call waits until it has played what it
            // holds, so it is not released while it reads the ring.
            unsafe { sys::ep_audio_close(self.channel) };
        }
    }
}
