use std::time::{Duration, Instant};

use ember_audio::AudioConfig;
use ember_core::Engine;
use ember_host::{Assets, Host, Mixer, Playing, TIMING_EVERY};
use ember_platform::{Event, FrameInfo, GameResult};
use ember_script::ScriptModule;
use ember_script::modules::storage::LockMode;

use crate::audio::{Ndsp, SAMPLE_RATE, STREAM_THRESHOLD};
use crate::gpu::Renderer;
use crate::input::{Hid, HidState};
#[cfg(feature = "replay")]
use crate::replay::Replay;
use crate::sys;

const DECODE_THREADS: usize = 1;
const THREAD_STACK: usize = 128 << 10;

struct Horizon {
    renderer: Renderer,
    hid: Hid,
    #[cfg(feature = "replay")]
    replay: Replay,
    timings: FrameTimes,
    started: Instant,
    last_frame: Option<u64>,
}

fn ms(duration: Duration) -> f32 {
    duration.as_secs_f32() * 1000.0
}

const VSYNC_MS: f32 = 16.71;
const HITCH: f32 = 3.0;

#[derive(Default)]
struct FrameTimes {
    frames: u32,
    update: f32,
    update_max: f32,
    draw: f32,
    draw_max: f32,
    gpu: f32,
    second_frames: u32,
    second: f32,
    over: [u32; 3],
    last: [f32; 4],
    pace: f32,
}

impl FrameTimes {
    fn add(&mut self, update: f32, draw: f32, wait: f32, second: Option<f32>) {
        // SAFETY: a plain citro3d query about the last frame the GPU finished.
        let gpu = unsafe { sys::C3D_GetDrawingTime() };
        self.frames += 1;
        self.update += update;
        self.update_max = self.update_max.max(update);
        self.draw += draw;
        self.draw_max = self.draw_max.max(draw);
        self.gpu += gpu;
        if let Some(second) = second {
            self.second_frames += 1;
            self.second += second;
        }
        self.last = [update, draw, wait, gpu];
    }

    fn interval(&mut self, frame: u64, ms: f32) {
        let vsyncs = (ms / VSYNC_MS).round();
        for (over, n) in self.over.iter_mut().zip(2..) {
            *over += u32::from(vsyncs >= n as f32);
        }
        let pace = if self.pace > 0.0 { self.pace } else { VSYNC_MS };
        if vsyncs >= HITCH && ms >= HITCH * pace {
            let [update, draw, wait, gpu] = std::mem::take(&mut self.last);
            log::info!(
                "hitch: frame {frame} took {ms:.1} ms: update {update:.1}, draw {draw:.1}, wait {wait:.1}, gpu {gpu:.1}"
            );
        }
        self.pace = pace + (ms.min(HITCH * pace) - pace) / 8.0;
    }

    fn report(&mut self) {
        if self.frames == 0 {
            return;
        }
        let n = self.frames as f32;
        log::info!(
            "frame: update {:.2} ms (max {:.2}), draw {:.2} ms (max {:.2}), gpu {:.2} ms, over {} frames; touch screen drawn in {} at {:.2} ms; {} frames over one vsync, {} over two, {} over three",
            self.update / n,
            self.update_max,
            self.draw / n,
            self.draw_max,
            self.gpu / n,
            self.frames,
            self.second_frames,
            self.second / self.second_frames.max(1) as f32,
            self.over[0],
            self.over[1],
            self.over[2]
        );
        *self = Self {
            pace: self.pace,
            last: self.last,
            ..Self::default()
        };
    }
}

impl Host for Horizon {
    fn size(&self) -> (u32, u32) {
        (crate::WINDOW_WIDTH, crate::WINDOW_HEIGHT)
    }

    fn second_screen(&self) -> Option<(u32, u32)> {
        Some((crate::SECOND_WIDTH, crate::SECOND_HEIGHT))
    }

    fn assets(&mut self) -> GameResult<Assets> {
        #[cfg(feature = "seek-lz4")]
        let assets = Assets::BlockDir(
            crate::ASSET_ROOT.into(),
            ember_asset::BlockFiles::new(ember_3ds_texture::BLOCK_FILE_EXTENSIONS)
                .with_decoder(crate::lz4::decode),
        );
        #[cfg(not(feature = "seek-lz4"))]
        let assets = Assets::Dir(crate::ASSET_ROOT.into());
        Ok(assets)
    }

    fn storage_dir(&mut self, project: &str) -> Option<std::path::PathBuf> {
        let dir = ember_host::storage_dir(crate::SAVE_ROOT, project);
        sys::open_log(&dir);
        Some(dir)
    }

    fn storage_lock(&self) -> LockMode {
        LockMode::InProcess
    }

    fn decode_threads(&self) -> Option<usize> {
        Some(DECODE_THREADS)
    }

    fn audio_config(&self) -> AudioConfig {
        AudioConfig {
            stream_threshold: STREAM_THRESHOLD,
            ..AudioConfig::default()
        }
    }

    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE
    }

    fn start_audio(&mut self, mixer: Mixer) -> Result<Playing, String> {
        Ndsp::start(mixer).map(Playing::new)
    }

    fn running(&mut self) -> bool {
        let start = Instant::now();
        // SAFETY: plain libctru calls on the main thread.
        let running = unsafe { sys::e3ds_main_loop() != 0 };
        self.started += start.elapsed();
        running
    }

    fn poll(&mut self, push: &mut dyn FnMut(Event)) {
        let start = Instant::now();
        if let Some(frame) = self.last_frame {
            self.timings.interval(frame, ms(start - self.started));
        }
        self.started = start;
        let mut raw = sys::Input::default();
        // SAFETY: a plain libctru call on the main thread; `raw` outlives the call.
        unsafe { sys::e3ds_input(&mut raw) };
        let state = HidState {
            held: raw.held,
            circle: (raw.circle_x, raw.circle_y),
            touch: (raw.touch_x, raw.touch_y),
        };
        #[cfg(feature = "replay")]
        let state = self.replay.apply(state);
        self.hid.events(state, !self.renderer.second_used, push);
    }

    fn render(&mut self, engine: &mut Engine, frame: &FrameInfo) -> GameResult {
        let started = Instant::now();
        self.renderer.render(engine);
        let wait = self.renderer.frame_wait;
        self.timings.add(
            ms(started - self.started),
            ms(started.elapsed().saturating_sub(wait)),
            ms(wait),
            self.renderer.second_time.map(ms),
        );
        self.last_frame = Some(frame.index);
        if (frame.index + 1).is_multiple_of(TIMING_EVERY) {
            self.timings.report();
            self.renderer.log_textures();
            if let Some(memory) = self.memory() {
                log::info!("memory: {memory}");
            }
        }
        Ok(())
    }

    fn waited(&self) -> Duration {
        self.renderer.frame_wait
    }

    fn memory(&self) -> Option<String> {
        let mut m = sys::Memory::default();
        // SAFETY: fills `m`.
        unsafe { sys::e3ds_memory(&mut m) };
        let kib = |b: u32| b / 1024;
        Some(format!(
            "heap {} KiB in use, {} KiB taken of {} KiB; linear {} KiB free of {} KiB; VRAM {} KiB free; app {} KiB of {} KiB",
            kib(m.heap_used),
            kib(m.heap_reserved),
            kib(m.heap_size),
            kib(m.linear_free),
            kib(m.linear_size),
            kib(m.vram_free),
            kib(m.app_used),
            kib(m.app_size)
        ))
    }
}

pub fn run() -> i32 {
    // SAFETY: no other thread runs yet.
    unsafe { std::env::set_var("RUST_MIN_STACK", THREAD_STACK.to_string()) };
    // SAFETY: called once, before any thread logs.
    unsafe { sys::e3ds_log_init() };
    ember_host::init_logging(sys::debug, |text| {
        let thread = std::thread::current();
        log::error!(
            "{text} (thread {}, {:?})",
            thread.name().unwrap_or("unnamed"),
            thread.id()
        );
        sys::flush_log();
    });
    log::info!("ember-3ds {} starting", env!("CARGO_PKG_VERSION"));
    // SAFETY: called once, before any other shim call.
    match unsafe { sys::e3ds_init() } {
        0 => {}
        4 => log::warn!("no RomFS in this .3dsx: the game has no assets"),
        5 => {
            log::error!("this build needs a larger app memory mode than this system gives it");
            return 0;
        }
        step => {
            log::error!("graphics start-up failed (step {step})");
            sys::open_log(&ember_host::storage_dir(crate::SAVE_ROOT, ""));
            return 1;
        }
    }
    crate::cooked::register();
    #[cfg(feature = "indexed-textures")]
    ember_3ds_texture::indexed::set_lz4_decoder(crate::lz4::decode);
    #[cfg(feature = "net-http")]
    let _sockets = crate::soc::Sockets::start();
    let code = match Renderer::new() {
        Some(renderer) => {
            let mut horizon = Horizon {
                renderer,
                hid: Hid::default(),
                #[cfg(feature = "replay")]
                replay: Replay::load(),
                timings: FrameTimes::default(),
                started: Instant::now(),
                last_frame: None,
            };
            let exit = ember_host::run(&mut horizon, || {
                Ok(ScriptModule::load_linked(ember_script::linked_exports())?)
            });
            horizon.timings.report();
            exit.code()
        }
        None => {
            log::error!("no linear memory for the first texture");
            1
        }
    };
    // SAFETY: the game has ended, so nothing draws any more. The renderer's textures go with the
    // rest of the app's memory when it exits.
    unsafe { sys::e3ds_exit() };
    code
}
