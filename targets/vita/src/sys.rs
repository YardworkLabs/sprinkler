use std::ffi::c_void;

#[repr(C)]
pub struct EvTexture {
    pub data: *mut c_void,
    pub width: u16,
    pub height: u16,
    pub format: u8,
    pub linear: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vertex {
    pub x: f32,
    pub y: f32,
    pub u: f32,
    pub v: f32,
    pub color: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    pub blend: u8,
    pub scissored: u8,
    pub scissor: [u16; 4],
    pub wvp: [f32; 16],
}

#[repr(C)]
#[derive(Default)]
pub struct Input {
    pub buttons: u32,
    pub lx: u8,
    pub ly: u8,
    pub rx: u8,
    pub ry: u8,
    pub touches: u32,
    pub ids: [u8; 8],
    pub x: [i16; 8],
    pub y: [i16; 8],
}

#[repr(C)]
#[derive(Default)]
pub struct Memory {
    pub heap_used: u32,
    pub heap_reserved: u32,
    pub heap_size: u32,
    pub textures_used: u32,
    pub textures_peak: u32,
    pub textures_size: u32,
    pub free_user: u32,
    pub free_cdram: u32,
}

pub const FORMAT_RGBA8: i32 = 0;
pub const FORMAT_A8: i32 = 1;
pub const FORMAT_CHANNELS: i32 = 2;
pub const READ_RGBA: i32 = 0;
pub const READ_COVERAGE: i32 = 1;
pub const READ_COVERAGE_PREMULTIPLIED: i32 = 2;
pub const READ_CHANNEL: i32 = 3;

#[cfg(feature = "render3d")]
pub mod r3d {
    use std::ffi::c_void;

    use ember_mesh3d::cache::Vertex;

    use super::EvTexture;

    #[repr(C)]
    pub struct SceneParams {
        pub projection: [[f32; 16]; 2],
        pub lights: [[f32; 4]; 24],
        pub scene: [[f32; 4]; 3],
        pub tone: u32,
    }

    #[repr(C)]
    pub struct DrawParams {
        pub vertex: [[f32; 4]; 9],
        pub material: [[f32; 4]; 3],
        pub vertices: *const Vertex,
        pub indices: *const u32,
        pub count: u32,
        pub texture: *const EvTexture,
        pub blend: u8,
        pub cull: u8,
        pub depth: u8,
        pub far: u8,
        pub wrap: [u8; 2],
    }

    #[cfg(target_os = "vita")]
    const _: () = assert!(
        size_of::<SceneParams>() == 564
            && size_of::<DrawParams>() == 216
            && std::mem::offset_of!(DrawParams, texture) == 204
            && std::mem::offset_of!(DrawParams, wrap) == 212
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
        pub fn ev_r3d_init(vertex: *const c_void, fragment: *const *const c_void) -> i32;
        pub fn ev_r3d_alloc(size: u32) -> *mut c_void;
        pub fn ev_r3d_free(p: *mut c_void);
        pub fn ev_r3d_memory(used: *mut u32, peak: *mut u32, size: *mut u32);
        pub fn ev_r3d_begin(scene: *const SceneParams);
        pub fn ev_r3d_draw(draw: *const DrawParams) -> i32;
        pub fn ev_r3d_end();
    }
}

unsafe extern "C" {
    pub fn ev_init() -> i32;
    pub fn ev_exit();
    pub fn ev_debug(text: *const u8, len: usize);
    pub fn ev_title_id(out: *mut u8, size: u32) -> i32;
    pub fn ev_memory(out: *mut Memory);
    pub fn ev_input(out: *mut Input);
    pub fn ev_stack_paint();
    pub fn ev_stack(size: *mut u32, used: *mut u32);
    #[cfg(dump_frames)]
    pub fn ev_reference(pixels: *mut u32);
    pub fn ev_texture_new(width: u16, height: u16, format: i32, linear: i32) -> *mut EvTexture;
    pub fn ev_texture_free(tex: *mut EvTexture);
    pub fn ev_frame_begin(clear: u32, white: *const EvTexture);
    pub fn ev_state(state: *const State);
    pub fn ev_draw(
        tex: *const EvTexture,
        read: i32,
        plane: i32,
        vertices: *const Vertex,
        quads: u32,
    ) -> i32;
    pub fn ev_frame_end();
    #[cfg(dump_frames)]
    pub fn ev_frame_pixels() -> *const u32;
    pub fn ev_audio_open(rate: u32, frames: u32) -> i32;
    pub fn ev_audio_output(port: i32, samples: *const i16) -> i32;
    pub fn ev_audio_close(port: i32);
    pub fn ev_audio_thread_priority();
}

pub fn debug(text: &str) {
    // SAFETY: the pointer and length describe `text`; sceClibPrintf only reads them.
    unsafe { ev_debug(text.as_ptr(), text.len()) }
}

pub fn stack_paint() {
    // SAFETY: only writes the stack below the call.
    unsafe { ev_stack_paint() }
}

pub fn stack_use() -> (u32, u32) {
    let (mut size, mut used) = (0, 0);
    // SAFETY: fills both.
    unsafe { ev_stack(&mut size, &mut used) };
    (size, used)
}

pub fn title_id() -> Option<String> {
    let mut buf = [0u8; 16];
    // SAFETY: the shim writes at most `buf.len()` bytes, NUL-terminated.
    if unsafe { ev_title_id(buf.as_mut_ptr(), buf.len() as u32) } == 0 {
        return None;
    }
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    std::str::from_utf8(&buf[..len])
        .ok()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
