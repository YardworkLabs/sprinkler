use std::path::PathBuf;
use std::time::Duration;

use ember_core::Engine;
use ember_host::audio::feed;
use ember_host::{Assets, Host, Mixer, Playing};
use ember_platform::{Event, FrameInfo, GameResult};
use ember_script::ScriptModule;

use crate::audio::{Port, SAMPLE_RATE};
use crate::gpu::Renderer;
use crate::input::{Controls, Finger, Pad};
use crate::sys;

struct Vita {
    renderer: Renderer,
    controls: Controls,
    fingers: Vec<Finger>,
    #[cfg(dump_frames)]
    storage: PathBuf,
    #[cfg(dump_frames)]
    dumps: Vec<u64>,
    #[cfg(dump_frames)]
    reference: Option<(u64, Vec<u32>)>,
}

impl Host for Vita {
    fn size(&self) -> (u32, u32) {
        (crate::WINDOW_WIDTH, crate::WINDOW_HEIGHT)
    }

    fn assets(&mut self) -> GameResult<Assets> {
        Ok(Assets::Dir(crate::ASSET_ROOT.into()))
    }

    fn storage_dir(&mut self, project: &str) -> Option<PathBuf> {
        let title = sys::title_id();
        let storage =
            ember_host::storage_dir(crate::SAVE_ROOT, title.as_deref().unwrap_or(project));
        #[cfg(dump_frames)]
        {
            self.storage = storage.clone();
        }
        Some(storage)
    }

    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE
    }

    fn start_audio(&mut self, mixer: Mixer) -> Result<Playing, String> {
        feed(Port::open()?, mixer)
    }

    fn poll(&mut self, push: &mut dyn FnMut(Event)) {
        let mut raw = sys::Input::default();
        // SAFETY: fills `raw`.
        unsafe { sys::ev_input(&mut raw) };
        let pad = Pad {
            buttons: raw.buttons,
            sticks: [raw.lx, raw.ly, raw.rx, raw.ry],
        };
        self.fingers.clear();
        self.fingers
            .extend((0..raw.touches as usize).map(|i| Finger {
                id: raw.ids[i],
                x: raw.x[i],
                y: raw.y[i],
            }));
        self.controls.events(pad, &self.fingers, push);
    }

    fn render(
        &mut self,
        engine: &mut Engine,
        #[cfg_attr(not(dump_frames), allow(unused_variables))] frame: &FrameInfo,
    ) -> GameResult {
        #[cfg(dump_frames)]
        if self.dumps.contains(&(frame.index + 1)) {
            let mut pixels = vec![0u32; DUMP_PIXELS];
            // SAFETY: the shim draws into the buffer until it is unset after the frame; the host keeps it until then.
            unsafe { sys::ev_reference(pixels.as_mut_ptr()) };
            self.reference = Some((frame.index + 1, pixels));
        }
        self.renderer.render(engine);
        Ok(())
    }

    fn waited(&self) -> Duration {
        self.renderer.waited
    }

    #[cfg(dump_frames)]
    fn present(&mut self) {
        if let Some((frame, pixels)) = self.reference.take() {
            // SAFETY: unsets the buffer before it is dropped.
            unsafe { sys::ev_reference(std::ptr::null_mut()) };
            dump_frame(&self.storage, frame, &pixels);
        }
    }

    fn memory(&self) -> Option<String> {
        Some(memory())
    }
}

#[cfg(dump_frames)]
impl Drop for Vita {
    fn drop(&mut self) {
        if self.reference.take().is_some() {
            // SAFETY: unsets the buffer of a failed frame before it is dropped.
            unsafe { sys::ev_reference(std::ptr::null_mut()) };
        }
    }
}

pub fn run() -> i32 {
    // SAFETY: no other thread runs yet.
    unsafe { std::env::set_var("RUST_MIN_STACK", (512 * 1024).to_string()) };
    sys::stack_paint();
    ember_host::init_logging(sys::debug, |text| log::error!("{text}"));
    log::info!("ember-vita {} starting", env!("CARGO_PKG_VERSION"));
    // SAFETY: called once, before any other shim call.
    let step = unsafe { sys::ev_init() };
    if step != 0 {
        log::error!("graphics start-up failed (step {step})");
        return 1;
    }
    let exit = match Renderer::new() {
        Some(renderer) => {
            let mut host = Vita {
                renderer,
                controls: Controls::default(),
                fingers: Vec::new(),
                #[cfg(dump_frames)]
                storage: PathBuf::new(),
                #[cfg(dump_frames)]
                dumps: ember_host::dump::frame_list(
                    option_env!("EMBER_VITA_DUMP_FRAMES").unwrap_or(""),
                ),
                #[cfg(dump_frames)]
                reference: None,
            };
            ember_host::run(&mut host, || {
                Ok(ScriptModule::load_linked(ember_script::linked_exports())?)
            })
            .code()
        }
        None => {
            log::error!("no texture memory for the first texture");
            1
        }
    };
    // SAFETY: the game has ended and the renderer is gone, so nothing draws any more.
    unsafe { sys::ev_exit() };
    exit
}

#[cfg(dump_frames)]
const DUMP_PIXELS: usize = (crate::WINDOW_WIDTH * crate::WINDOW_HEIGHT) as usize;

#[cfg(dump_frames)]
fn dump_frame(storage: &std::path::Path, frame: u64, reference: &[u32]) {
    // SAFETY: the shim waits for the GPU and returns the frame's buffer, which no one writes until
    // two more frames have begun.
    let drawn = unsafe { std::slice::from_raw_parts(sys::ev_frame_pixels(), DUMP_PIXELS) };
    for (name, pixels) in [
        (format!("frame-{frame}.tga"), drawn),
        (format!("frame-{frame}-cpu.tga"), reference),
    ] {
        let width = crate::WINDOW_WIDTH as usize;
        let tga = ember_host::dump::tga(width as u16, crate::WINDOW_HEIGHT as u16, |x, y| {
            let [r, g, b, _] = pixels[y * width + x].to_le_bytes();
            [r, g, b]
        });
        ember_host::dump::save(&storage.join(name), &tga);
    }
}

fn memory() -> String {
    let mut m = sys::Memory::default();
    // SAFETY: fills `m`.
    unsafe { sys::ev_memory(&mut m) };
    let (stack, stack_used) = sys::stack_use();
    let kib = |b: u32| b / 1024;
    format!(
        "heap {} KiB in use, {} KiB taken of {} KiB; textures {} KiB in use (peak {} KiB) of {} KiB; free user {} KiB, CDRAM {} KiB; main stack {} of {} KiB used",
        kib(m.heap_used),
        kib(m.heap_reserved),
        kib(m.heap_size),
        kib(m.textures_used),
        kib(m.textures_peak),
        kib(m.textures_size),
        kib(m.free_user),
        kib(m.free_cdram),
        kib(stack_used),
        kib(stack)
    )
}
