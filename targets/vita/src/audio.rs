pub const SAMPLE_RATE: u32 = 48_000;
pub const FRAMES: u32 = 512;

#[cfg(target_os = "vita")]
pub use port::Port;

#[cfg(target_os = "vita")]
mod port {
    use ember_host::audio::{Ring, Sink};

    use super::{FRAMES, SAMPLE_RATE};
    use crate::sys;

    pub struct Port {
        port: i32,
        ring: Ring,
        late: u32,
    }

    impl Port {
        pub fn open() -> Result<Port, String> {
            // SAFETY: a plain SceAudioOut call.
            let port = unsafe { sys::ev_audio_open(SAMPLE_RATE, FRAMES) };
            if port < 0 {
                return Err(format!("no output port ({port:#x})"));
            }
            Ok(Port {
                port,
                ring: Ring::new(FRAMES as usize),
                late: 0,
            })
        }
    }

    impl Sink for Port {
        fn describe(&self) -> String {
            format!("SceAudioOut at {SAMPLE_RATE} Hz, {FRAMES} frames a buffer")
        }

        fn on_feed_thread(&mut self) {
            sys::stack_paint();
            // SAFETY: changes the calling thread's own priority.
            unsafe { sys::ev_audio_thread_priority() };
        }

        fn buffer(&mut self) -> Option<&mut [i16]> {
            Some(self.ring.next_buffer())
        }

        fn hand(&mut self, late: bool) -> bool {
            self.late += u32::from(late);
            // SAFETY: the ring's current buffer holds FRAMES stereo frames and outlives the call, which blocks
            // until the port has taken them.
            let result = unsafe { sys::ev_audio_output(self.port, self.ring.last_buffer()) };
            if result < 0 {
                log::error!(
                    "audio: the output port failed ({result:#x}), so the game is silent from here"
                );
            }
            result >= 0
        }

        fn finish(&mut self) -> String {
            let (size, used) = sys::stack_use();
            format!(
                ", {} handed over late; stack {} of {} KiB used",
                self.late,
                used / 1024,
                size / 1024
            )
        }
    }

    impl Drop for Port {
        fn drop(&mut self) {
            // SAFETY: the port is open and nothing else uses it. A null buffer waits until the last one has
            // played, so the port is not released while it reads the ring.
            unsafe {
                sys::ev_audio_output(self.port, std::ptr::null());
                sys::ev_audio_close(self.port);
            }
        }
    }
}
