pub mod audio;
pub mod dump;
pub mod pad;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ember_asset::{FsSource, Loader, MemorySource, PackSource, Source};
use ember_audio::{Audio, AudioConfig, BackendRequest, DecodeWorkers};
use ember_core::Engine;
use ember_core::ember_gfx::{self, SecondScreen};
use ember_platform::{Event, FrameInfo, FrameLoop, Game, GameResult, LoopConfig, native_clock};
use ember_script::modules::storage::{LockMode, StorageSettings};
use log::{LevelFilter, Log, Metadata, Record};

pub use audio::{Mixer, Playing};
pub use ember_project::PhysicsBackend;

pub const PROJECT_ASSET: &str = "project.emproj";
pub const TIMING_EVERY: u64 = 600;

pub enum Assets {
    Dir(PathBuf),
    #[cfg(feature = "seek-lz4")]
    BlockDir(PathBuf, ember_asset::BlockFiles),
    Pack(&'static [u8]),
}

impl Assets {
    pub fn open(self) -> Arc<dyn Source> {
        match self {
            Assets::Dir(root) => {
                log::info!("assets: {}", root.display());
                Arc::new(FsSource::new(root))
            }
            #[cfg(feature = "seek-lz4")]
            Assets::BlockDir(root, blocks) => {
                log::info!("assets: {}", root.display());
                Arc::new(FsSource::over(ember_asset::AssetRoots::with_block_files(
                    [root],
                    blocks,
                )))
            }
            Assets::Pack([]) => {
                log::warn!("no pack in this build: the game has no assets");
                Arc::new(MemorySource::new())
            }
            Assets::Pack(bytes) => match PackSource::from_bytes(bytes.to_vec()) {
                Ok(pack) => Arc::new(pack),
                Err(e) => {
                    log::error!("the embedded pack: {e}");
                    Arc::new(MemorySource::new())
                }
            },
        }
    }
}

pub trait Host {
    fn size(&self) -> (u32, u32);
    fn second_screen(&self) -> Option<(u32, u32)> {
        None
    }
    fn assets(&mut self) -> GameResult<Assets>;
    fn storage_dir(&mut self, _project: &str) -> Option<PathBuf> {
        None
    }
    fn storage_lock(&self) -> LockMode {
        LockMode::Os
    }
    fn decode_threads(&self) -> Option<usize> {
        None
    }
    fn audio_config(&self) -> AudioConfig {
        AudioConfig::default()
    }
    fn default_physics(&self) -> PhysicsBackend {
        PhysicsBackend::Box3d
    }
    fn max_frames(&self) -> GameResult<Option<u64>> {
        Ok(None)
    }
    fn clock(&self) -> fn() -> f64 {
        native_clock
    }
    fn sample_rate(&self) -> u32;
    fn start_audio(&mut self, mixer: Mixer) -> Result<Playing, String>;
    fn running(&mut self) -> bool {
        true
    }
    fn poll(&mut self, push: &mut dyn FnMut(Event));
    fn render(&mut self, engine: &mut Engine, frame: &FrameInfo) -> GameResult;
    fn waited(&self) -> Duration {
        Duration::ZERO
    }
    fn present(&mut self) {}
    fn quit_requested(&mut self) -> bool {
        false
    }
    fn memory(&self) -> Option<String> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Quit { frames: u64 },
    Closed { frames: u64 },
    Failed,
}

impl Exit {
    pub fn code(self) -> i32 {
        i32::from(self == Exit::Failed)
    }

    pub fn by_game(self) -> bool {
        !matches!(self, Exit::Closed { .. })
    }
}

pub fn run<H: Host + ?Sized, G: Game>(host: &mut H, load: impl FnOnce() -> GameResult<G>) -> Exit {
    let exit = match play(host, load) {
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
    log_memory(host, "exit");
    exit
}

fn play<H: Host + ?Sized, G: Game>(
    host: &mut H,
    load: impl FnOnce() -> GameResult<G>,
) -> GameResult<Exit> {
    let assets = host.assets()?.open();
    let project = project(&*assets);
    let mut config = project.config;
    if let Some(frames) = host.max_frames()? {
        config.max_frames = Some(frames);
    }
    let mut game = load()?;
    let mut engine = Engine::new();
    engine.services.insert(Loader::new(assets));
    if let Some(dir) = host.storage_dir(&project.name) {
        engine
            .services
            .insert(StorageSettings::in_dir(dir).with_lock(host.storage_lock()));
    }
    if let Some(threads) = host.decode_threads() {
        engine.services.insert(DecodeWorkers::new(threads));
    }
    if let Some((width, height)) = host.second_screen() {
        engine.services.insert(SecondScreen {
            size: ember_gfx::Vec2::new(width as f32, height as f32),
            ..SecondScreen::default()
        });
    }
    #[cfg(feature = "box3d")]
    install_physics(
        &mut engine,
        project.physics.unwrap_or(host.default_physics()),
    );
    let playing = start_audio(host, &mut engine);
    let mut frame_loop = FrameLoop::new(engine, config, host.clock());
    let (width, height) = host.size();
    frame_loop.resize(width, height, 1.0);
    frame_loop.init(&mut game)?;
    log_memory(host, "scripts started");
    let mut timing = Timing::default();
    let exit = loop {
        if !host.running() {
            break Exit::Closed {
                frames: frame_loop.frames(),
            };
        }
        let started = Instant::now();
        host.poll(&mut |event| frame_loop.push(event));
        let outcome = frame_loop.frame(&mut game, |engine, frame| {
            host.render(engine, frame).map(|()| None)
        })?;
        timing.add(started.elapsed().saturating_sub(host.waited()));
        host.present();
        let frames = frame_loop.frames();
        if frames == 1 {
            log_memory(host, "first frame");
        }
        if frames.is_multiple_of(TIMING_EVERY) {
            log::info!("{timing}");
        }
        if outcome.exit || host.quit_requested() {
            break Exit::Quit { frames };
        }
    };
    frame_loop.shutdown(&mut game);
    drop(playing);
    log::info!("{timing}");
    Ok(exit)
}

fn start_audio<H: Host + ?Sized>(host: &mut H, engine: &mut Engine) -> Option<Playing> {
    let config = host.audio_config();
    let audio = Audio::new(AudioConfig {
        backend: BackendRequest::External {
            sample_rate: host.sample_rate(),
        },
        ..config
    });
    let Some(renderer) = audio.renderer() else {
        engine.services.insert(audio);
        return None;
    };
    match host.start_audio(Mixer::new(renderer, host.sample_rate())) {
        Ok(playing) => {
            engine.services.insert(audio);
            Some(playing)
        }
        Err(reason) => {
            log::warn!("audio: {reason}, so the game is silent");
            engine.services.insert(Audio::new(AudioConfig {
                backend: BackendRequest::Null,
                ..config
            }));
            None
        }
    }
}

#[cfg(feature = "box3d")]
pub fn install_physics(engine: &mut Engine, physics: PhysicsBackend) {
    if physics == PhysicsBackend::Box3d {
        ember_physics::register();
        engine
            .services
            .insert(ember_collision::CollisionBackend::Box3d);
    }
}

fn log_memory<H: Host + ?Sized>(host: &H, when: &str) {
    if let Some(memory) = host.memory() {
        log::info!("memory at {when}: {memory}");
    }
}

#[derive(Default)]
pub struct Timing {
    frames: u32,
    total: Duration,
    slowest: Duration,
}

impl Timing {
    pub fn add(&mut self, frame: Duration) {
        self.frames += 1;
        self.total += frame;
        self.slowest = self.slowest.max(frame);
    }
}

impl std::fmt::Display for Timing {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let mean = self.total / self.frames.max(1);
        write!(
            f,
            "frame time: mean {:.2} ms, max {:.2} ms over {} frames",
            ms(mean),
            ms(self.slowest),
            self.frames
        )
    }
}

pub struct Project {
    pub config: LoopConfig,
    pub name: String,
    pub physics: Option<PhysicsBackend>,
}

pub fn project(assets: &dyn Source) -> Project {
    let parsed = assets
        .read(PROJECT_ASSET)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
            ember_project::parse(text).map_err(|e| e.to_string())
        });
    match parsed {
        Ok(project) => {
            let name = project
                .project
                .id
                .clone()
                .unwrap_or_else(|| project.project.name.clone());
            let physics = project.engine.physics;
            Project {
                name,
                physics,
                config: LoopConfig::from_project_file(project),
            }
        }
        Err(e) => {
            log::warn!("{PROJECT_ASSET}: {e}");
            Project {
                name: String::new(),
                config: LoopConfig::default(),
                physics: None,
            }
        }
    }
}

pub fn storage_dir(root: impl AsRef<Path>, name: &str) -> PathBuf {
    let folder: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    root.as_ref().join(if folder.chars().all(|c| c == '.') {
        "ember".into()
    } else {
        folder
    })
}

pub fn frame_limit(variable: &str, value: Option<&str>) -> GameResult<Option<u64>> {
    value
        .map(|frames| {
            frames
                .parse()
                .map_err(|_| format!("{variable}={frames} is not a frame count").into())
        })
        .transpose()
}

struct LineLog {
    write: fn(&str),
}

impl Log for LineLog {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = if record.target() == "script" {
            record.args().to_string()
        } else {
            format!("{}: {}", record.target(), record.args())
        };
        (self.write)(&line);
    }

    fn flush(&self) {}
}

pub fn init_logging(write: fn(&str), panicked: fn(&str)) {
    if log::set_logger(Box::leak(Box::new(LineLog { write }))).is_ok() {
        log::set_max_level(LevelFilter::Info);
    }
    std::panic::set_hook(Box::new(move |info| panicked(&format!("panic: {info}"))));
}

#[cfg(test)]
mod tests;
