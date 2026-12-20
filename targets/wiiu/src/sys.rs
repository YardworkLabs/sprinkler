use std::ffi::{CString, c_void};

use crate::input::Input;
use crate::quad::Vertex;

#[repr(C)]
#[derive(Default)]
pub struct Memory {
    pub heap_used: u32,
    pub heap_reserved: u32,
    pub mem2_size: u32,
}

#[repr(C)]
pub struct EwiiuTexture {
    _opaque: [u8; 0],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    pub blend: u8,
    pub scissored: u8,
    pub scissor: [u16; 4],
    pub wvp: [f32; 16],
}

pub const FORMAT_RGBA8: i32 = 0;
pub const FORMAT_A8: i32 = 1;
pub const READ_RGBA: i32 = 0;
pub const READ_COVERAGE: i32 = 1;
pub const READ_COVERAGE_PREMULTIPLIED: i32 = 2;
pub const READ_PLANE: i32 = 3;

unsafe extern "C" {
    fn ewiiu_gfx_init() -> bool;
    fn ewiiu_gfx_size(width: *mut u32, height: *mut u32);
    fn ewiiu_gfx_shutdown();
    pub fn ewiiu_draw_init() -> bool;
    pub fn ewiiu_texture_new(
        width: u32,
        height: u32,
        format: i32,
        linear: i32,
    ) -> *mut EwiiuTexture;
    pub fn ewiiu_texture_free(texture: *mut EwiiuTexture);
    pub fn ewiiu_texture_write(
        texture: *mut EwiiuTexture,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        src: *const u8,
        stride: u32,
    );
    pub fn ewiiu_frame_begin(clear: u32) -> u32;
    pub fn ewiiu_state(state: *const State);
    pub fn ewiiu_draw(
        texture: *const EwiiuTexture,
        read: i32,
        plane: i32,
        vertices: *const Vertex,
        quads: u32,
    ) -> bool;
    pub fn ewiiu_frame_end(
        dump: *mut *const u8,
        width: *mut u32,
        height: *mut u32,
        pitch: *mut u32,
    );
}

#[cfg(feature = "render3d")]
pub mod r3d {
    use std::ffi::c_void;

    use ember_mesh3d::cache::Vertex;

    use super::EwiiuTexture;

    #[repr(C)]
    pub struct SceneParams {
        pub projection: [[f32; 16]; 2],
        pub lights: [[f32; 4]; 32],
        pub scene: [[f32; 4]; 4],
    }

    #[repr(C)]
    pub struct DrawParams {
        pub vertex: [[f32; 4]; 9],
        pub material: [[f32; 4]; 3],
        pub vertices: *const Vertex,
        pub indices: *const u32,
        pub vertex_count: u32,
        pub count: u32,
        pub texture: *const EwiiuTexture,
        pub blend: u8,
        pub cull: u8,
        pub depth: u8,
        pub far: u8,
        pub wrap: [u8; 2],
    }

    const _: () = assert!(
        size_of::<SceneParams>() == 704
            && size_of::<DrawParams>() == 220
            && std::mem::offset_of!(DrawParams, texture) == 208
            && std::mem::offset_of!(DrawParams, wrap) == 216
    );

    pub const BLEND_OPAQUE: u8 = 0;
    pub const BLEND_ALPHA: u8 = 1;
    pub const BLEND_PREMULTIPLIED: u8 = 2;
    pub const BLEND_ADDITIVE: u8 = 3;
    pub const BLEND_MULTIPLY: u8 = 4;
    pub const CULL_BACK: u8 = 0;
    pub const CULL_FRONT: u8 = 1;
    pub const CULL_NONE: u8 = 2;
    pub const DEPTH_TEST: u8 = 1;
    pub const DEPTH_WRITE: u8 = 2;
    pub const WRAP_REPEAT: u8 = 0;
    pub const WRAP_MIRROR: u8 = 1;
    pub const WRAP_CLAMP: u8 = 2;

    unsafe extern "C" {
        pub fn ewiiu_r3d_init(gsh: *const c_void) -> bool;
        pub fn ewiiu_r3d_shutdown();
        pub fn ewiiu_r3d_alloc(size: u32) -> *mut c_void;
        pub fn ewiiu_r3d_free(p: *mut c_void);
        pub fn ewiiu_r3d_flush(p: *const c_void, size: u32);
        pub fn ewiiu_r3d_begin(scene: *const SceneParams);
        pub fn ewiiu_r3d_draw(draw: *const DrawParams);
        pub fn ewiiu_r3d_end();
    }
}

unsafe extern "C" {
    fn ewiiu_report(text: *const u8, len: usize);
    fn ewiiu_fatal(text: *const std::ffi::c_char);
    fn ewiiu_run_game(body: unsafe extern "C" fn(*mut c_void), context: *mut c_void) -> bool;
    fn ewiiu_proc_init();
    fn ewiiu_proc_running() -> bool;
    fn ewiiu_proc_leave();
    fn ewiiu_proc_shutdown();
    fn ewiiu_memory(out: *mut Memory);
    fn ewiiu_input_init();
    fn ewiiu_input_read(out: *mut Input);
    fn ewiiu_input_shutdown();
    fn ewiiu_audio_open() -> bool;
    fn ewiiu_audio_position() -> u32;
    fn ewiiu_audio_write(at: u32, left: *const i16, right: *const i16, frames: u32);
    fn ewiiu_audio_close();
    fn ewiiu_audio_thread_priority();
}

pub fn report(text: &str) {
    // SAFETY: the pointer and length describe `text`; the call only reads them.
    unsafe { ewiiu_report(text.as_ptr(), text.len()) }
}

pub fn fatal(text: &str) {
    let text = CString::new(text.replace('\0', " ")).unwrap_or_default();
    // SAFETY: a NUL-terminated string.
    unsafe { ewiiu_fatal(text.as_ptr()) }
}

pub fn run_game(body: impl FnOnce()) -> bool {
    unsafe extern "C" fn call(context: *mut c_void) {
        // SAFETY: `context` is the `&mut dyn FnMut()` below, alive until ewiiu_run_game returns.
        let body = unsafe { &mut *context.cast::<&mut dyn FnMut()>() };
        body();
    }
    let mut body = Some(body);
    let mut once = || {
        if let Some(body) = body.take() {
            body();
        }
    };
    let mut dynamic: &mut dyn FnMut() = &mut once;
    // SAFETY: the context outlives the call, which joins the thread before it returns.
    unsafe { ewiiu_run_game(call, (&raw mut dynamic).cast()) }
}

pub fn proc_init() {
    // SAFETY: once, on the game thread.
    unsafe { ewiiu_proc_init() }
}

pub fn proc_running() -> bool {
    // SAFETY: after proc_init, on the same thread.
    unsafe { ewiiu_proc_running() }
}

pub fn proc_leave() {
    // SAFETY: after proc_init, on the same thread.
    unsafe { ewiiu_proc_leave() }
}

pub fn proc_shutdown() {
    // SAFETY: after proc_init, on the same thread.
    unsafe { ewiiu_proc_shutdown() }
}

pub fn memory() -> Memory {
    let mut m = Memory::default();
    // SAFETY: fills `m`.
    unsafe { ewiiu_memory(&mut m) };
    m
}

pub struct Gfx {
    pub width: u32,
    pub height: u32,
}

impl Gfx {
    pub fn start() -> Option<Self> {
        // SAFETY: once, on the game thread, after ProcUI.
        if !unsafe { ewiiu_gfx_init() } {
            return None;
        }
        let (mut width, mut height) = (0, 0);
        // SAFETY: after a successful init; fills both.
        unsafe { ewiiu_gfx_size(&mut width, &mut height) };
        Some(Self { width, height })
    }
}

impl Drop for Gfx {
    fn drop(&mut self) {
        // SAFETY: GX2 is up (`start`) and no frame is open: frames begin and end within one call of the renderer.
        unsafe { ewiiu_gfx_shutdown() }
    }
}

pub struct Pads(());

impl Pads {
    pub fn start() -> Self {
        // SAFETY: once, before any read.
        unsafe { ewiiu_input_init() };
        Self(())
    }

    pub fn read(&mut self, input: &mut Input) {
        // SAFETY: KPAD is up; fills `input`, whose layout is the shim's EwiiuInput.
        unsafe { ewiiu_input_read(input) }
    }
}

impl Drop for Pads {
    fn drop(&mut self) {
        // SAFETY: KPAD is up, and `read` borrows `self`, so none is in flight.
        unsafe { ewiiu_input_shutdown() }
    }
}

pub fn audio_open() -> bool {
    // SAFETY: once, on the game thread (core 1).
    unsafe { ewiiu_audio_open() }
}

pub fn audio_position() -> u32 {
    // SAFETY: reads a word AX's frame callback writes.
    unsafe { ewiiu_audio_position() }
}

pub fn audio_write(at: u64, left: &[i16], right: &[i16]) {
    let frames = left.len().min(right.len());
    // SAFETY: after audio_open, before audio_close; both runs hold `frames` samples.
    unsafe {
        ewiiu_audio_write(
            (at % u64::from(crate::audio::RING)) as u32,
            left.as_ptr(),
            right.as_ptr(),
            frames as u32,
        )
    }
}

pub fn audio_close() {
    // SAFETY: after audio_open, with no write in flight.
    unsafe { ewiiu_audio_close() }
}

pub fn audio_thread_priority() {
    // SAFETY: changes the calling thread's own priority.
    unsafe { ewiiu_audio_thread_priority() }
}
