use std::path::Path;
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ember_asset::Loader;
use ember_audio::{Audio, AudioConfig, BackendRequest};
use ember_core::Engine;
use ember_core::platform::{LifecycleEvent, PlatformExtras};
use ember_host::{Assets, Exit, Mixer, Playing, TIMING_EVERY, Timing};
use ember_platform::{Event, FrameLoop, Game, GameResult, native_clock};
use ember_render::{NativeWindow, PipelineCacheDir, RenderOptions, Renderer};
use ember_script::modules::storage::{LockMode, StorageSettings};

use crate::audio::Audout;
use crate::input::{Controls, Finger};
use crate::sys;

pub fn run<G: Game>(load: impl FnOnce() -> GameResult<G>) -> i32 {
    ember_host::init_logging(sys::debug, |text| log::error!("{text}"));
    log::info!("ember-switch {} starting", env!("CARGO_PKG_VERSION"));
    // SAFETY: called once, before anything reads romfs:/.
    let romfs = unsafe { sys::esw_init() };
    if romfs != 0 {
        log::warn!("no RomFS in this NRO ({romfs:#x}): the game has no assets");
    }
    #[cfg(feature = "net-http")]
    // SAFETY: called once; the matching exit runs after the game has stopped.
    let sockets = unsafe { sys::esw_sockets_init() };
    #[cfg(feature = "net-http")]
    if sockets != 0 {
        log::warn!(
            "net: socketInitializeDefault failed ({sockets:#x}), so the game has no network"
        );
    }
    let exit = match play(load) {
        Ok(exit) => {
            if let Exit::Quit { frames } | Exit::Closed { frames } = exit {
                log::info!(
                    "exited after {frames} frames{}",
                    if exit.by_game() {
                        ""
                    } else {
                        ", closed by the system"
                    }
                );
            }
            exit
        }
        Err(e) => {
            log::error!("{e}");
            Exit::Failed
        }
    };
    log::info!("memory at exit: {}", memory());
    // SAFETY: the game has stopped, so nothing uses the sockets or romfs any more.
    unsafe {
        #[cfg(feature = "net-http")]
        if sockets == 0 {
            sys::esw_sockets_exit();
        }
        sys::esw_exit();
    }
    exit.code()
}

fn play<G: Game>(load: impl FnOnce() -> GameResult<G>) -> GameResult<Exit> {
    let assets = Assets::Dir(crate::ASSET_ROOT.into()).open();
    let (project, render) = crate::project(&*assets);
    let storage = ember_host::storage_dir(crate::SAVE_ROOT, &project.name);
    let dirs = [storage.as_path(), Path::new(crate::ASSET_ROOT)];
    let dumps = crate::dump_frames(&dirs);
    let mut config = project.config;
    config.fixed_dt = crate::fixed_dt(&dirs);
    if let Some(&last) = dumps.last() {
        config.max_frames = Some(last);
    }
    let mut game = load()?;
    let mut engine = Engine::new();
    engine.services.insert(Loader::new(assets));
    engine
        .services
        .insert(StorageSettings::in_dir(&storage).with_lock(LockMode::InProcess));
    engine
        .services
        .get_or_insert_with(PlatformExtras::default)
        .screenshots_supported = true;
    #[cfg(feature = "box3d")]
    ember_host::install_physics(
        &mut engine,
        project.physics.unwrap_or(ember_host::PhysicsBackend::Box3d),
    );
    let playing = start_audio(&mut engine);
    let mut frame_loop = FrameLoop::new(engine, config, native_clock);
    let mut screen = Screen::open(&mut frame_loop, render, &storage)?;
    frame_loop.init(&mut game)?;
    log::info!("memory at scripts started: {}", memory());

    // SAFETY: once, before the first input read.
    unsafe { sys::esw_input_init() };
    let mut controls = Controls::default();
    let mut fingers = Vec::new();
    let mut focused = true;
    if !dumps.is_empty() {
        log::info!(
            "dumping frames {dumps:?} to {}, then quitting",
            storage.display()
        );
    }
    let mut timing = Timing::default();
    let mut presenting = Duration::ZERO;
    let exit = loop {
        // SAFETY: libnx's applet loop; false once the system asks the app to exit.
        if !unsafe { sys::esw_main_loop() } {
            break Exit::Closed {
                frames: frame_loop.frames(),
            };
        }
        let started = Instant::now();
        // SAFETY: a plain applet query.
        let now_focused = unsafe { sys::esw_focused() };
        if now_focused != focused {
            focused = now_focused;
            log::info!("{}", if focused { "focus back" } else { "focus lost" });
            frame_loop.push(Event::Focus(focused));
            frame_loop.push_lifecycle(if focused {
                LifecycleEvent::Resumed
            } else {
                LifecycleEvent::Suspended
            });
            if focused {
                frame_loop.reset_clock();
            }
        }
        screen.follow_mode(&mut frame_loop)?;

        let mut raw = sys::Input::default();
        // SAFETY: fills `raw`.
        unsafe { sys::esw_input(&mut raw) };
        fingers.clear();
        fingers.extend((0..raw.touches as usize).map(|i| Finger {
            id: raw.ids[i],
            x: raw.x[i],
            y: raw.y[i],
        }));
        controls.events(&raw.pads, &fingers, screen.size.0, |e| frame_loop.push(e));

        let frame = frame_loop.frames() + 1;
        if dumps.binary_search(&frame).is_ok() {
            frame_loop
                .engine
                .requests
                .capture_screenshot(storage.join(format!("frame-{frame}.png")));
        }
        let renderer = &mut screen.renderer;
        let outcome = frame_loop.frame(&mut game, |engine, _| -> GameResult<_> {
            renderer.poll_screenshots();
            renderer.begin_screenshots_deferred(&mut engine.requests);
            renderer.render_frame(engine)?;
            renderer.poll_screenshots();
            Ok(Some(renderer.size()))
        })?;
        let present =
            Duration::from_secs_f64(screen.renderer.take_frame_timings().present.max(0.0));
        timing.add(started.elapsed().saturating_sub(present));
        presenting += present;
        if outcome.resized {
            screen.apply_size(&mut frame_loop);
        }
        let frames = frame_loop.frames();
        if frames == 1 {
            log::info!("memory at first frame: {}", memory());
        }
        if frames.is_multiple_of(TIMING_EVERY) {
            log::info!(
                "{timing}, plus {:.2} ms of present a frame",
                mean_ms(presenting, frames)
            );
        }
        if outcome.exit {
            break Exit::Quit { frames };
        }
    };
    frame_loop.shutdown(&mut game);
    screen.renderer.flush_screenshots();
    drop(playing);
    log::info!(
        "{timing}, plus {:.2} ms of present a frame",
        mean_ms(presenting, frame_loop.frames())
    );
    Ok(exit)
}

fn mean_ms(total: Duration, frames: u64) -> f64 {
    total.as_secs_f64() * 1000.0 / frames.max(1) as f64
}

fn start_audio(engine: &mut Engine) -> Option<Playing> {
    let silent = |engine: &mut Engine, reason: String| {
        log::warn!("audio: {reason}, so the game is silent");
        engine
            .services
            .insert(Audio::new_null(AudioConfig::default().max_voices));
        None
    };
    let out = match Audout::open() {
        Ok(out) => out,
        Err(reason) => return silent(engine, reason),
    };
    let sample_rate = out.sample_rate;
    let audio = Audio::new(AudioConfig {
        backend: BackendRequest::External { sample_rate },
        ..AudioConfig::default()
    });
    let Some(renderer) = audio.renderer() else {
        engine.services.insert(audio);
        return None;
    };
    match ember_host::audio::feed(out, Mixer::new(renderer, sample_rate)) {
        Ok(playing) => {
            engine.services.insert(audio);
            Some(playing)
        }
        Err(reason) => silent(engine, reason),
    }
}

struct Screen {
    window: Arc<NativeWindow>,
    renderer: Box<Renderer>,
    docked: bool,
    size: (u32, u32),
}

impl Screen {
    fn open(
        frame_loop: &mut FrameLoop,
        render: RenderOptions,
        storage: &Path,
    ) -> GameResult<Screen> {
        // SAFETY: a plain applet query.
        let docked = unsafe { sys::esw_docked() };
        let size = crate::resolution(docked);
        // SAFETY: libnx's default window lives as long as the process.
        let window = NonNull::new(unsafe { sys::esw_window(size.0, size.1) })
            .ok_or("could not size the default window")?;
        // SAFETY: as above.
        let window = Arc::new(unsafe { NativeWindow::new(window, size.0, size.1) });
        let options = RenderOptions {
            pipeline_cache: PipelineCacheDir::Path(storage.join("pipeline-cache")),
            ..render
        };
        let mut renderer = Box::new(Renderer::new_windowed_with(window.clone(), options)?);
        renderer.publish_graphics_info(&mut frame_loop.engine.services);
        renderer.set_frame_timing(Some(native_clock));
        let info = renderer.adapter_info();
        log::info!(
            "GPU: {} ({:?}, driver {} {}), quality {:?}",
            info.name,
            info.backend,
            info.driver,
            info.driver_info,
            renderer.quality_profile().tier
        );
        log::info!(
            "{}x{} {}",
            size.0,
            size.1,
            if docked { "docked" } else { "handheld" }
        );
        let mut screen = Screen {
            window,
            renderer,
            docked,
            size,
        };
        frame_loop.resize(size.0, size.1, crate::scale_factor(size.1));
        screen.apply_size(frame_loop);
        Ok(screen)
    }

    fn apply_size(&mut self, frame_loop: &mut FrameLoop) {
        let (width, height) = frame_loop.render_size();
        self.renderer.resize(width, height);
        let (width, height) = self.renderer.size();
        frame_loop.set_target_size(width, height);
    }

    fn follow_mode(&mut self, frame_loop: &mut FrameLoop) -> GameResult {
        // SAFETY: a plain applet query.
        let docked = unsafe { sys::esw_docked() };
        if docked == self.docked {
            return Ok(());
        }
        let size = crate::resolution(docked);
        log::info!(
            "{} at {}x{}",
            if docked { "docked" } else { "handheld" },
            size.0,
            size.1
        );
        self.renderer.suspend();
        // SAFETY: the renderer has let go of the window's buffers.
        if unsafe { sys::esw_window(size.0, size.1) }.is_null() {
            return Err("could not resize the default window".into());
        }
        self.window.set_inner_size(size.0, size.1);
        self.renderer.resume(self.window.clone())?;
        self.docked = docked;
        self.size = size;
        frame_loop.resize(size.0, size.1, crate::scale_factor(size.1));
        self.apply_size(frame_loop);
        frame_loop.mark_visual_dirty();
        Ok(())
    }
}

fn memory() -> String {
    // SAFETY: reads newlib's heap bounds and malloc statistics.
    let free = unsafe { sys::esw_heap_free() };
    format!("heap {} MiB free", free >> 20)
}
