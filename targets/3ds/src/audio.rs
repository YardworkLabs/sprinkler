pub const SAMPLE_RATE: u32 = 32_728;
pub const STREAM_THRESHOLD: usize = 256 << 10;

#[cfg(target_os = "horizon")]
pub use ndsp::Ndsp;

#[cfg(target_os = "horizon")]
mod ndsp {
    use std::ffi::c_void;

    use ember_host::Mixer;

    use super::SAMPLE_RATE;
    use crate::sys;

    pub struct Ndsp {
        mixer: *mut Mixer,
    }

    unsafe extern "C" fn fill(ctx: *mut c_void, out: *mut i16, frames: u32) {
        // SAFETY: `ctx` is the speaker's Mixer, used by this thread alone until e3ds_audio_stop
        // joins it; `out` holds `frames` stereo frames.
        let (mixer, out) = unsafe {
            (
                &mut *ctx.cast::<Mixer>(),
                std::slice::from_raw_parts_mut(out, frames as usize * 2),
            )
        };
        mixer.fill(out);
    }

    impl Ndsp {
        pub fn start(mixer: Mixer) -> Result<Ndsp, String> {
            let mixer = Box::into_raw(Box::new(mixer));
            // SAFETY: `mixer` stays alive until Drop stops the thread that uses it.
            let result = unsafe { sys::e3ds_audio_start(SAMPLE_RATE, fill, mixer.cast()) };
            if result != 0 {
                // SAFETY: the thread did not start, so nothing else holds `mixer`.
                drop(unsafe { Box::from_raw(mixer) });
                return Err(match result {
                    sys::AUDIO_NO_MEMORY => "no linear memory for the wave buffers".into(),
                    sys::AUDIO_NO_THREAD => "the audio thread did not start".into(),
                    _ => {
                        format!("NDSP did not start ({result:#x}; it needs sdmc:/3ds/dspfirm.cdc)")
                    }
                });
            }
            log::info!("audio: NDSP at {SAMPLE_RATE} Hz");
            Ok(Ndsp { mixer })
        }
    }

    impl Drop for Ndsp {
        fn drop(&mut self) {
            // SAFETY: joins the audio thread, after which nothing uses `mixer`.
            unsafe { sys::e3ds_audio_stop() };
            let (mut queued, mut underruns) = (0, 0);
            // SAFETY: plain reads of the shim's counters.
            unsafe { sys::e3ds_audio_stats(&mut queued, &mut underruns) };
            // SAFETY: created by Box::into_raw in start, and the thread is gone.
            let mixer = unsafe { Box::from_raw(self.mixer) };
            log::info!(
                "audio: {}; {queued} wave buffers played, {underruns} ran dry",
                mixer.stats()
            );
        }
    }
}
