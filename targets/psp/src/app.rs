use ember_core::Engine;
use ember_host::audio::feed;
use ember_host::{Assets, Host, Mixer, Playing};
use ember_platform::{Event, FrameInfo, GameResult};
use ember_script::ScriptModule;

use crate::audio::{Channel, SAMPLE_RATE};
use crate::gpu::Renderer;
use crate::input::{Controls, Pad};
use crate::sys;

struct Psp {
    renderer: Renderer,
    controls: Controls,
}

impl Host for Psp {
    fn size(&self) -> (u32, u32) {
        (crate::WINDOW_WIDTH, crate::WINDOW_HEIGHT)
    }

    fn assets(&mut self) -> GameResult<Assets> {
        Ok(Assets::Dir(std::env::current_dir()?))
    }

    fn storage_dir(&mut self, project: &str) -> Option<std::path::PathBuf> {
        Some(ember_host::storage_dir(crate::SAVE_ROOT, project))
    }

    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE
    }

    fn start_audio(&mut self, mixer: Mixer) -> Result<Playing, String> {
        feed(Channel::open()?, mixer)
    }

    fn poll(&mut self, push: &mut dyn FnMut(Event)) {
        let mut raw = sys::Input::default();
        // SAFETY: fills `raw`.
        unsafe { sys::ep_input(&mut raw) };
        self.controls.events(
            &Pad {
                buttons: raw.buttons,
                stick: [raw.lx, raw.ly],
            }
            .reading(),
            push,
        );
    }

    fn render(&mut self, engine: &mut Engine, _: &FrameInfo) -> GameResult {
        self.renderer.render(engine);
        Ok(())
    }

    fn present(&mut self) {
        // SAFETY: the frame's drawing has finished.
        unsafe { sys::ep_present() };
    }

    fn quit_requested(&mut self) -> bool {
        // SAFETY: reads a flag.
        unsafe { sys::ep_exit_requested() != 0 }
    }

    fn memory(&self) -> Option<String> {
        Some(memory())
    }
}

pub fn run() -> i32 {
    // SAFETY: no other thread runs yet.
    unsafe { std::env::set_var("RUST_MIN_STACK", (256 * 1024).to_string()) };
    sys::stack_paint();
    ember_host::init_logging(
        |line| println!("{line}"),
        |text| {
            log::error!("{text}");
            // SAFETY: ends the game; nothing runs after it.
            unsafe { sys::ep_exit_game() }
        },
    );
    log::info!("ember-psp {} starting", env!("CARGO_PKG_VERSION"));
    log::info!("memory at start: {}", memory());
    // SAFETY: called once, before any other shim call that draws.
    let step = unsafe { sys::ep_init() };
    if step != 0 {
        log::error!("start-up failed (step {step})");
        return 1;
    }
    let mut host = Psp {
        renderer: Renderer::new(),
        controls: Controls::default(),
    };
    let exit = ember_host::run(&mut host, || {
        Ok(ScriptModule::load_linked(ember_script::linked_exports())?)
    });
    drop(host);
    // SAFETY: the game has ended and the renderer is gone, so nothing draws any more.
    unsafe { sys::ep_exit() };
    exit.code()
}

fn memory() -> String {
    let m = sys::memory();
    let (stack, stack_used) = sys::stack_use();
    let kib = |b: u32| b / 1024;
    format!(
        "heap {} KiB in use, {} KiB taken of {} KiB; C# runtime block {} KiB; free {} KiB (largest block {} KiB); main stack {} of {} KiB used",
        kib(m.heap_used),
        kib(m.heap_taken),
        kib(m.heap_size),
        kib(m.runtime_size),
        kib(m.free_total),
        kib(m.free_largest),
        kib(stack_used),
        kib(stack)
    )
}
