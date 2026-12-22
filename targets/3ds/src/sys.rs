use std::ffi::{CString, c_char, c_void};
use std::path::Path;

use ember_quad2d::draw::Mat4;

use crate::citro::CitroQuad;

#[repr(C)]
pub struct C3dTex {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Default)]
pub struct Input {
    pub held: u32,
    pub circle_x: i16,
    pub circle_y: i16,
    pub touch_x: u16,
    pub touch_y: u16,
}

#[repr(C)]
#[derive(Default)]
pub struct Memory {
    pub heap_used: u32,
    pub heap_reserved: u32,
    pub heap_size: u32,
    pub linear_free: u32,
    pub linear_size: u32,
    pub vram_free: u32,
    pub app_used: u32,
    pub app_size: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    pub blend: u8,
    pub combine: u8,
    pub saturation: u8,
    pub scissored: u8,
    pub add: u32,
    pub sub: u32,
    pub scissor: [u16; 4],
    pub view: Mat4,
}

const _: () = {
    assert!(size_of::<Input>() == 12 && std::mem::offset_of!(Input, touch_y) == 10);
    assert!(size_of::<Memory>() == 32);
    assert!(size_of::<CitroQuad>() == 52 && std::mem::offset_of!(CitroQuad, colors) == 36);
    assert!(
        size_of::<State>() == 84
            && std::mem::offset_of!(State, scissor) == 12
            && std::mem::offset_of!(State, view) == 20
    );
};

pub const COMBINE_TINT: u8 = 0;
pub const COMBINE_ADJUST: u8 = 1;
pub const COMBINE_COVERAGE: u8 = 2;
pub const AUDIO_NO_MEMORY: i32 = -1;
pub const AUDIO_NO_THREAD: i32 = -2;

unsafe extern "C" {
    pub fn e3ds_log_init();
    pub fn e3ds_log_open(dir: *const c_char);
    pub fn e3ds_log_flush();
    pub fn e3ds_init() -> i32;
    pub fn e3ds_exit();
    pub fn e3ds_main_loop() -> i32;
    pub fn e3ds_debug(text: *const u8, len: usize);
    pub fn e3ds_input(out: *mut Input);
    pub fn e3ds_memory(out: *mut Memory);
    pub fn e3ds_frame_begin(top_clear: u32, white: *mut C3dTex);
    pub fn e3ds_second_begin(clear: u32);
    pub fn e3ds_take_resumed() -> i32;
    pub fn e3ds_frame_end();
    pub fn e3ds_texture_new(
        width: u16,
        height: u16,
        magnify: i32,
        minify: i32,
        format: i32,
    ) -> *mut C3dTex;
    pub fn e3ds_texture_data(tex: *mut C3dTex) -> *mut c_void;
    pub fn e3ds_texture_flush(tex: *mut C3dTex);
    pub fn e3ds_texture_free(tex: *mut C3dTex);
    pub fn linearSpaceFree() -> u32;
    pub fn e3ds_draw(tex: *mut C3dTex, quad: *const CitroQuad) -> i32;
    pub fn e3ds_state(state: *const State);
    pub fn e3ds_audio_start(
        rate: u32,
        fill: unsafe extern "C" fn(ctx: *mut c_void, out: *mut i16, frames: u32),
        ctx: *mut c_void,
    ) -> i32;
    pub fn e3ds_audio_stop();
    pub fn e3ds_audio_stats(queued: *mut u32, underruns: *mut u32);
    pub fn C3D_GetDrawingTime() -> f32;
}

pub fn debug(text: &str) {
    // SAFETY: the pointer and length describe `text`; the shim only reads them.
    unsafe { e3ds_debug(text.as_ptr(), text.len()) }
}

pub fn open_log(dir: &Path) {
    let Ok(dir) = CString::new(dir.to_string_lossy().into_owned()) else {
        return;
    };
    // SAFETY: `dir` is a NUL-terminated string that outlives the call.
    unsafe { e3ds_log_open(dir.as_ptr()) }
}

pub fn flush_log() {
    // SAFETY: the shim locks the log itself.
    unsafe { e3ds_log_flush() }
}

#[cfg(feature = "render3d")]
pub mod r3d {
    use std::ffi::c_void;

    use crate::mesh_cache::Vertex;

    use super::C3dTex;
    use crate::lighting::{DistanceLut, Lut};

    #[repr(C)]
    pub struct LightParams {
        pub position: [f32; 4],
        pub direction: [f32; 3],
        pub color: [f32; 3],
        pub spot: *const Lut,
        pub distance: *const DistanceLut,
    }

    #[repr(C)]
    pub struct SceneParams {
        pub projection: [[f32; 4]; 4],
        pub far_projection: [[f32; 4]; 4],
        pub hemisphere: [f32; 4],
        pub lights: *const LightParams,
        pub light_count: u32,
        pub hemisphere_texture: *mut C3dTex,
    }

    #[repr(C)]
    pub struct DrawParams {
        pub model_view: [[f32; 4]; 4],
        pub normal: [[f32; 4]; 3],
        pub color: [f32; 4],
        pub uv: [f32; 4],
        pub specular: u32,
        pub emissive: u32,
        pub vertices: *const Vertex,
        pub indices: *const u16,
        pub count: u32,
        pub texture: *mut C3dTex,
        pub specular_lut: *const Lut,
        pub blend: u8,
        pub cull: u8,
        pub depth: u8,
        pub lit: u8,
        pub alpha_ref: u8,
        pub wrap: [u8; 2],
        pub vertex_colors: u8,
        pub far: u8,
    }

    const _: () = {
        assert!(size_of::<Vertex>() == 28 && std::mem::offset_of!(Vertex, normal) == 24);
        assert!(
            size_of::<LightParams>() == 48 && std::mem::offset_of!(LightParams, distance) == 44
        );
        assert!(
            size_of::<SceneParams>() == 156
                && std::mem::offset_of!(SceneParams, hemisphere_texture) == 152
        );
        assert!(
            size_of::<DrawParams>() == 184 && std::mem::offset_of!(DrawParams, specular_lut) == 168
        );
        assert!(std::mem::offset_of!(DrawParams, far) == 180);
        assert!(size_of::<Lut>() == 1024);
        assert!(
            size_of::<DistanceLut>() == 1032
                && std::mem::offset_of!(DistanceLut, bias) == 1024
                && std::mem::offset_of!(DistanceLut, scale) == 1028
        );
    };

    pub const BLEND_OPAQUE: u8 = 0;
    pub const BLEND_ALPHA: u8 = 1;
    pub const BLEND_PREMULTIPLIED: u8 = 2;
    pub const BLEND_ADDITIVE: u8 = 3;
    pub const BLEND_MULTIPLY: u8 = 4;
    pub const DEPTH_TEST: u8 = 1;
    pub const DEPTH_WRITE: u8 = 2;
    pub const WRAP_CLAMP: u8 = 0;
    pub const WRAP_REPEAT: u8 = 2;
    pub const WRAP_MIRROR: u8 = 3;
    pub const CULL_NONE: u8 = 0;
    pub const CULL_FRONT_CCW: u8 = 1;
    pub const CULL_BACK_CCW: u8 = 2;
    pub const VRAM: usize = 0x1F00_0000;
    pub const VRAM_SIZE: usize = 0x60_0000;
    pub const TRANSFER_RAW_COPY: u32 = 8;

    unsafe extern "C" {
        pub fn e3ds_r3d_init(shbin: *mut u32, size: u32) -> i32;
        pub fn e3ds_r3d_begin(scene: *const SceneParams);
        pub fn e3ds_r3d_draw(draw: *const DrawParams) -> i32;
        pub fn e3ds_r3d_draw_part(draw: *const DrawParams) -> i32;
        pub fn e3ds_r3d_end(white: *mut C3dTex);
        pub fn linearAlloc(size: usize) -> *mut c_void;
        pub fn linearFree(mem: *mut c_void);
        pub fn vramAlloc(size: usize) -> *mut c_void;
        pub fn vramFree(mem: *mut c_void);
        pub fn GSPGPU_FlushDataCache(address: *const c_void, size: u32) -> i32;
        pub fn GSPGPU_InvalidateDataCache(address: *mut c_void, size: u32) -> i32;
        pub fn C3D_SyncTextureCopy(
            input: *mut u32,
            input_dim: u32,
            output: *mut u32,
            output_dim: u32,
            size: u32,
            flags: u32,
        );
        pub fn C3D_GetProcessingTime() -> f32;
    }
}
