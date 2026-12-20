use std::ffi::c_void;

#[repr(C)]
#[derive(Default)]
pub struct Video {
    pub width: u32,
    pub height: u32,
    pub refresh_hz: u32,
}

#[repr(C)]
pub struct Texture {
    pub data: *mut c_void,
    pub size: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vertex {
    pub x: f32,
    pub y: f32,
    pub color: u32,
    pub u: f32,
    pub v: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    pub blend: u8,
    pub scissored: u8,
    pub scissor: [u16; 4],
    pub matrix: [f32; 16],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pad {
    pub kind: u8,
    pub expansion: u8,
    pub ir_valid: u8,
    pub buttons: u32,
    pub sticks: [f32; 4],
    pub triggers: [f32; 2],
    pub ir: [f32; 2],
}

#[repr(C)]
#[derive(Default)]
pub struct Memory {
    pub heap_used: u32,
    pub heap_reserved: u32,
    pub mem1_free: u32,
    pub mem2_free: u32,
    pub stack_size: u32,
    pub runtime_size: u32,
}

const _: () = assert!(
    size_of::<Video>() == 12
        && size_of::<Vertex>() == 20
        && std::mem::offset_of!(Vertex, color) == 8
        && size_of::<State>() == 76
        && std::mem::offset_of!(State, scissor) == 2
        && std::mem::offset_of!(State, matrix) == 12
        && size_of::<Pad>() == 40
        && std::mem::offset_of!(Pad, buttons) == 4
        && std::mem::offset_of!(Pad, ir) == 32
        && size_of::<Memory>() == 24
);

pub const FORMAT_RGBA8: i32 = 0;
pub const FORMAT_I8: i32 = 1;
pub const READ_RGBA: i32 = 0;
pub const READ_COVERAGE: i32 = 1;
pub const READ_COVERAGE_PREMULTIPLIED: i32 = 2;
pub const READ_CHANNEL: i32 = 3;
pub const PAD_WII_REMOTE: u8 = 1;
pub const PAD_GAMECUBE: u8 = 2;

unsafe extern "C" {
    pub fn ewii_init();
    pub fn ewii_start(out: *mut Video) -> i32;
    pub fn ewii_report(text: *const u8, len: usize);
    pub fn ewii_exit_requested() -> i32;
    pub fn ewii_exit() -> !;
    pub fn ewii_memory(out: *mut Memory);
    pub fn ewii_stack_paint();
    pub fn ewii_stack_used() -> u32;
    pub fn ewii_texture_new(width: u16, height: u16, format: i32, linear: i32) -> *mut Texture;
    pub fn ewii_texture_free(tex: *mut Texture);
    pub fn ewii_texture_written(tex: *const Texture);
    pub fn ewii_frame_begin();
    pub fn ewii_state(state: *const State);
    pub fn ewii_draw(
        tex: *const Texture,
        read: i32,
        plane: i32,
        vertices: *const Vertex,
        quads: u32,
    );
    pub fn ewii_frame_end();
    pub fn ewii_present();
    pub fn ewii_pads(out: *mut [Pad; 8]);
    pub fn ewii_audio_open(rate: u32, frames: u32) -> i32;
    pub fn ewii_audio_next() -> *mut i16;
    pub fn ewii_audio_queue();
    pub fn ewii_audio_starved() -> u32;
    pub fn ewii_audio_stop();
    pub fn ewii_audio_close();
    pub fn ewii_audio_thread_priority();
}

pub fn report(text: &str) {
    // SAFETY: the pointer and length describe `text`; OSReport only reads them.
    unsafe { ewii_report(text.as_ptr(), text.len()) }
}

pub fn memory() -> Memory {
    let mut m = Memory::default();
    // SAFETY: fills `m`.
    unsafe { ewii_memory(&mut m) };
    m
}

pub fn pads() -> [Pad; 8] {
    let mut pads = [Pad::default(); 8];
    // SAFETY: fills the eight pads.
    unsafe { ewii_pads(&mut pads) };
    pads
}

#[cfg(all(libogc, feature = "render3d"))]
pub mod r3d {
    use std::ffi::c_void;

    use super::Texture;

    #[repr(C)]
    pub struct Light {
        pub position: [f32; 3],
        pub direction: [f32; 3],
        pub angle: [f32; 3],
        pub distance: [f32; 3],
        pub color: u32,
    }

    #[repr(C)]
    pub struct Scene {
        pub projection: [[f32; 4]; 4],
        pub far_projection: [[f32; 4]; 4],
        pub lights: *const Light,
        pub light_count: u32,
        pub hemisphere: *mut Texture,
        pub orthographic: u8,
    }

    #[repr(C)]
    pub struct Draw {
        pub model_view: [[f32; 4]; 3],
        pub normal: [[f32; 4]; 3],
        pub uv: [[f32; 4]; 2],
        pub hemisphere: [[f32; 4]; 2],
        pub color: u32,
        pub ambient: u32,
        pub emissive: u32,
        pub vertices: *const c_void,
        pub list: *const u8,
        pub list_size: u32,
        pub texture: *mut Texture,
        pub blend: u8,
        pub cull: u8,
        pub depth: u8,
        pub lit: u8,
        pub alpha_ref: u8,
        pub wrap: [u8; 2],
        pub vertex_colors: u8,
        pub far: u8,
    }

    const _: () =
        assert!(size_of::<Light>() == 52 && size_of::<Scene>() == 144 && size_of::<Draw>() == 200);

    pub const BLEND_OPAQUE: u8 = 0;
    pub const BLEND_ALPHA: u8 = 1;
    pub const BLEND_PREMULTIPLIED: u8 = 2;
    pub const BLEND_ADDITIVE: u8 = 3;
    pub const BLEND_MULTIPLY: u8 = 4;
    pub const CULL_NONE: u8 = 0;
    pub const CULL_FRONT: u8 = 1;
    pub const CULL_BACK: u8 = 2;
    pub const DEPTH_TEST: u8 = 1;
    pub const DEPTH_WRITE: u8 = 2;
    pub const WRAP_CLAMP: u8 = 0;
    pub const WRAP_REPEAT: u8 = 1;
    pub const WRAP_MIRROR: u8 = 2;

    unsafe extern "C" {
        pub fn ewii_r3d_begin(scene: *const Scene);
        pub fn ewii_r3d_draw(draw: *const Draw);
        pub fn ewii_r3d_end();
        pub fn ewii_r3d_flush(data: *const c_void, size: u32);
    }
}
