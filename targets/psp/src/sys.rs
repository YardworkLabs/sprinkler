use std::ffi::c_void;

#[repr(C)]
pub struct EpTexture {
    pub data: *mut c_void,
    pub width: u16,
    pub height: u16,
    pub format: u8,
    pub linear: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vertex {
    pub u: f32,
    pub v: f32,
    pub color: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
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
#[derive(Default)]
pub struct Input {
    pub buttons: u32,
    pub lx: u8,
    pub ly: u8,
}

#[repr(C)]
#[derive(Default)]
pub struct Memory {
    pub heap_used: u32,
    pub heap_taken: u32,
    pub heap_size: u32,
    pub runtime_size: u32,
    pub free_total: u32,
    pub free_largest: u32,
}

const _: () = {
    use std::mem::offset_of;
    assert!(
        offset_of!(EpTexture, width) == size_of::<*mut c_void>()
            && offset_of!(EpTexture, format) == size_of::<*mut c_void>() + 4
    );
    assert!(
        size_of::<EpTexture>()
            == (size_of::<*mut c_void>() + 6).next_multiple_of(align_of::<*mut c_void>())
    );
    assert!(
        size_of::<Vertex>() == 24 && offset_of!(Vertex, color) == 8 && offset_of!(Vertex, x) == 12
    );
    assert!(
        size_of::<State>() == 76
            && offset_of!(State, scissor) == 2
            && offset_of!(State, matrix) == 12
    );
    assert!(size_of::<Input>() == 8 && offset_of!(Input, lx) == 4);
    assert!(size_of::<Memory>() == 24 && offset_of!(Memory, free_largest) == 20);
};

pub const FORMAT_RGBA8: i32 = 0;
pub const FORMAT_A8: i32 = 1;
pub const READ_RGBA: i32 = 0;
pub const READ_COVERAGE: i32 = 1;
pub const READ_COVERAGE_PREMULTIPLIED: i32 = 2;
pub const READ_CHANNEL: i32 = 3;

unsafe extern "C" {
    pub fn ep_init() -> i32;
    pub fn ep_exit();
    pub fn ep_exit_game() -> !;
    pub fn ep_exit_requested() -> i32;
    pub fn ep_memory(out: *mut Memory);
    pub fn ep_input(out: *mut Input);
    pub fn ep_stack_paint();
    pub fn ep_stack(size: *mut u32, used: *mut u32);
    pub fn ep_texture_new(width: u16, height: u16, format: i32, linear: i32) -> *mut EpTexture;
    pub fn ep_texture_free(tex: *mut EpTexture);
    pub fn ep_texture_written(tex: *const EpTexture);
    pub fn ep_frame_begin(clear: u32);
    pub fn ep_state(state: *const State);
    pub fn ep_draw(
        tex: *const EpTexture,
        read: i32,
        plane: i32,
        vertices: *const Vertex,
        quads: u32,
    ) -> i32;
    pub fn ep_frame_end();
    pub fn ep_present();
    pub fn ep_audio_open(frames: i32) -> i32;
    pub fn ep_audio_output(channel: i32, samples: *const i16) -> i32;
    pub fn ep_audio_close(channel: i32);
    pub fn ep_audio_thread_priority();
}

#[cfg(feature = "render3d")]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MeshVertex {
    pub uv: [f32; 2],
    pub color: u32,
    pub normal: [f32; 3],
    pub position: [f32; 3],
}

#[cfg(feature = "render3d")]
pub mod r3d {
    use std::ffi::c_void;

    use super::EpTexture;

    pub const LIGHTS: usize = 4;

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct Light {
        pub position: [f32; 3],
        pub direction: [f32; 3],
        pub attenuation: [f32; 3],
        pub exponent: f32,
        pub cutoff: f32,
        pub kind: u8,
        pub specular: u8,
    }

    #[repr(C)]
    pub struct Scene {
        pub projection: [f32; 16],
        pub far_projection: [f32; 16],
        pub lights: *const Light,
        pub light_count: u32,
    }

    #[repr(C)]
    pub struct Draw {
        pub model_view: [f32; 16],
        pub vertices: *const super::MeshVertex,
        pub indices: *const u16,
        pub count: u32,
        pub copied: u32,
        pub texture: *const EpTexture,
        pub uv_scale: [f32; 2],
        pub ambient: u32,
        pub emissive: u32,
        pub diffuse: [u32; LIGHTS],
        pub specular: [u32; LIGHTS],
        pub shininess: f32,
        pub lights: u8,
        pub blend: u8,
        pub cull: u8,
        pub depth: u8,
        pub alpha_ref: u8,
        pub repeat: u8,
        pub vertex_colors: u8,
        pub far: u8,
        pub two_sided: u8,
        pub powered: u8,
    }

    pub const DIRECTIONAL: u8 = 0;
    pub const POINT: u8 = 1;
    pub const SPOT: u8 = 2;
    pub const BLEND_OPAQUE: u8 = 0;
    pub const BLEND_ALPHA: u8 = 1;
    pub const BLEND_PREMULTIPLIED: u8 = 2;
    pub const BLEND_ADDITIVE: u8 = 3;
    pub const BLEND_MULTIPLY: u8 = 4;
    pub const CULL_NONE: u8 = 0;
    pub const CULL_BACK: u8 = 1;
    pub const CULL_FRONT: u8 = 2;
    pub const DEPTH_TEST: u8 = 1;
    pub const DEPTH_WRITE: u8 = 2;
    pub const REPEAT_U: u8 = 1;
    pub const REPEAT_V: u8 = 2;

    const _: () = assert!(size_of::<super::MeshVertex>() == 36);
    #[cfg(psp)]
    const _: () = {
        assert!(size_of::<Light>() == 48 && std::mem::offset_of!(Light, kind) == 44);
        assert!(size_of::<Scene>() == 136 && std::mem::offset_of!(Scene, lights) == 128);
        assert!(size_of::<Draw>() == 148 && std::mem::offset_of!(Draw, shininess) == 132);
        assert!(std::mem::offset_of!(Draw, powered) == 145);
    };

    unsafe extern "C" {
        pub fn ep_writeback(data: *const c_void, bytes: u32);
        pub fn ep_r3d_begin(scene: *const Scene);
        pub fn ep_r3d_room() -> u32;
        pub fn ep_r3d_draw(draw: *const Draw) -> i32;
        pub fn ep_r3d_end() -> u32;
    }
}

pub fn stack_paint() {
    // SAFETY: only writes the stack below the call.
    unsafe { ep_stack_paint() }
}

pub fn stack_use() -> (u32, u32) {
    let (mut size, mut used) = (0, 0);
    // SAFETY: fills both.
    unsafe { ep_stack(&mut size, &mut used) };
    (size, used)
}

pub fn memory() -> Memory {
    let mut m = Memory::default();
    // SAFETY: fills `m`.
    unsafe { ep_memory(&mut m) };
    m
}
