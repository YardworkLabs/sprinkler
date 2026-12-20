use ember_core::Engine;
use ember_host::audio::feed;
use ember_host::{Assets, Host, Mixer, Playing};
use ember_platform::{Event, FrameInfo, GameResult};
use ember_script::ScriptModule;

use crate::audio::{SAMPLE_RATE, Voice};
use crate::gx::Renderer;
use crate::input::Controls;
use crate::sys;

struct Wii {
    video: sys::Video,
    renderer: Renderer,
    controls: Controls,
}

impl Host for Wii {
    fn size(&self) -> (u32, u32) {
        (self.video.width, self.video.height)
    }

    fn assets(&mut self) -> GameResult<Assets> {
        Ok(Assets::Pack(include_bytes!(env!("EMBER_WII_PACK_FILE"))))
    }

    fn max_frames(&self) -> GameResult<Option<u64>> {
        ember_host::frame_limit("EMBER_WII_MAX_FRAMES", option_env!("EMBER_WII_MAX_FRAMES"))
    }

    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE
    }

    fn start_audio(&mut self, mixer: Mixer) -> Result<Playing, String> {
        feed(Voice::open()?, mixer)
    }

    fn poll(&mut self, push: &mut dyn FnMut(Event)) {
        self.controls.events(sys::pads(), push);
    }

    fn render(&mut self, engine: &mut Engine, _: &FrameInfo) -> GameResult {
        self.renderer.render(engine);
        Ok(())
    }

    fn present(&mut self) {
        // SAFETY: the frame's drawing has finished.
        unsafe { sys::ewii_present() };
    }

    fn quit_requested(&mut self) -> bool {
        // SAFETY: reads a flag.
        unsafe { sys::ewii_exit_requested() != 0 }
    }

    fn memory(&self) -> Option<String> {
        Some(memory())
    }
}

pub fn run(load: impl FnOnce() -> GameResult<ScriptModule>) -> ! {
    // SAFETY: no other thread runs yet.
    unsafe { std::env::set_var("RUST_MIN_STACK", (256 * 1024).to_string()) };
    // SAFETY: called once, first.
    unsafe {
        sys::ewii_init();
        sys::ewii_stack_paint();
    }
    ember_host::init_logging(sys::report, |text| {
        sys::report(text);
        // SAFETY: never returns.
        unsafe { sys::ewii_exit() }
    });
    log::info!("ember-wii {} starting", env!("CARGO_PKG_VERSION"));
    log::info!("memory at start: {}", memory());
    let mut video = sys::Video::default();
    // SAFETY: called once, before any other shim call that draws or reads the controllers.
    match unsafe { sys::ewii_start(&mut video) } {
        0 => {
            log::info!(
                "video: {}x{} at {} Hz",
                video.width,
                video.height,
                video.refresh_hz
            );
            let renderer = Renderer::new(video.width, video.height);
            ember_host::run(
                &mut Wii {
                    video,
                    renderer,
                    controls: Controls::default(),
                },
                load,
            );
        }
        step => log::error!("start-up failed (step {step})"),
    }
    // SAFETY: nothing draws or plays any more.
    unsafe { sys::ewii_exit() }
}

fn memory() -> String {
    let m = sys::memory();
    // SAFETY: reads the main stack.
    let stack_used = unsafe { sys::ewii_stack_used() };
    let free = if cfg!(target_abi = "gamecube") {
        format!("{} KiB free", m.mem1_free >> 10)
    } else {
        format!(
            "MEM1 {} KiB free, MEM2 {} KiB free",
            m.mem1_free >> 10,
            m.mem2_free >> 10
        )
    };
    format!(
        "heap {} KiB in use of {} KiB taken; {free}; main stack {} of {} KiB used; C# runtime block {} KiB",
        m.heap_used >> 10,
        m.heap_reserved >> 10,
        stack_used >> 10,
        m.stack_size >> 10,
        m.runtime_size >> 10
    )
}
