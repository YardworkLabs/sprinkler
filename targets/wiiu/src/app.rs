use std::path::PathBuf;
use std::time::Duration;

use ember_core::{Engine, Vec2};
use ember_host::audio::feed;
use ember_host::{Assets, Host, Mixer, PhysicsBackend, Playing};
use ember_platform::{Event, FrameInfo, GameResult};
use ember_script::ScriptModule;

use crate::audio::{SAMPLE_RATE, Voices};
use crate::gpu::Renderer;
use crate::input::{self, Controls, Input};
use crate::sys;

const MAX_FRAMES: Option<&str> = option_env!("EMBER_WIIU_MAX_FRAMES");

struct WiiU {
    size: (u32, u32),
    renderer: Renderer,
    pads: sys::Pads,
    controls: Controls,
    input: Input,
    touch_scale: Vec2,
    dumps: Vec<u64>,
}

impl Host for WiiU {
    fn size(&self) -> (u32, u32) {
        self.size
    }

    fn assets(&mut self) -> GameResult<Assets> {
        let bytes: &'static [u8] = include_bytes!(env!("EMBER_WIIU_PACK_FILE"));
        Ok(if bytes.is_empty() {
            Assets::Dir(crate::CONTENT.into())
        } else {
            Assets::Pack(bytes)
        })
    }

    fn storage_dir(&mut self, project: &str) -> Option<PathBuf> {
        Some(ember_host::storage_dir(crate::SAVE_ROOT, project))
    }

    fn default_physics(&self) -> PhysicsBackend {
        PhysicsBackend::Basic
    }

    fn max_frames(&self) -> GameResult<Option<u64>> {
        ember_host::frame_limit("EMBER_WIIU_MAX_FRAMES", MAX_FRAMES)
    }

    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE
    }

    fn start_audio(&mut self, mixer: Mixer) -> Result<Playing, String> {
        feed(Voices::open()?, mixer)
    }

    fn running(&mut self) -> bool {
        sys::proc_running()
    }

    fn poll(&mut self, push: &mut dyn FnMut(Event)) {
        self.pads.read(&mut self.input);
        self.controls.events(&self.input, self.touch_scale, push);
    }

    fn render(&mut self, engine: &mut Engine, frame: &FrameInfo) -> GameResult {
        let number = frame.index + 1;
        if let Some(tga) = self.renderer.render(engine, self.dumps.contains(&number)) {
            ember_host::dump::save(
                &PathBuf::from(crate::DUMP_DIR).join(format!("frame-{number}.tga")),
                &tga,
            );
        }
        Ok(())
    }

    fn waited(&self) -> Duration {
        self.renderer.waited
    }

    fn memory(&self) -> Option<String> {
        let m = sys::memory();
        Some(format!(
            "heap {} KiB in use of {} KiB taken; MEM2 {} MiB",
            m.heap_used >> 10,
            m.heap_reserved >> 10,
            m.mem2_size >> 20
        ))
    }
}

pub fn run(load: impl FnOnce() -> GameResult<ScriptModule>) {
    ember_host::init_logging(sys::report, |text| {
        sys::report(text);
        sys::fatal(text);
    });
    log::info!("ember-wiiu {} starting", env!("CARGO_PKG_VERSION"));
    let started = sys::run_game(|| {
        sys::proc_init();
        let gfx = sys::Gfx::start();
        let by_game = match &gfx {
            Some(gfx) => play(gfx, load),
            None => {
                log::error!("GX2 did not start");
                true
            }
        };
        if by_game && MAX_FRAMES.is_none() {
            sys::proc_leave();
        }
        drop(gfx);
        sys::proc_shutdown();
    });
    if !started {
        log::error!("the game thread did not start");
    }
}

fn play(gfx: &sys::Gfx, load: impl FnOnce() -> GameResult<ScriptModule>) -> bool {
    let (width, height) = (gfx.width, gfx.height);
    log::info!("video: GX2, {width}x{height} on the TV, mirrored to the GamePad");
    let target = Vec2::new(width as f32, height as f32);
    let Some(renderer) = Renderer::new(target) else {
        log::error!("no memory for the renderer");
        return true;
    };
    let mut host = WiiU {
        size: (width, height),
        renderer,
        pads: sys::Pads::start(),
        controls: Controls::default(),
        input: Input::default(),
        touch_scale: Vec2::new(
            target.x / input::TOUCH_SIZE.x,
            target.y / input::TOUCH_SIZE.y,
        ),
        dumps: ember_host::dump::frame_list(option_env!("EMBER_WIIU_DUMP_FRAMES").unwrap_or("")),
    };
    let exit = ember_host::run(&mut host, load);
    log::info!("drew {} quads", host.renderer.drawn);
    exit.by_game()
}
