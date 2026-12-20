use std::collections::HashMap;
use std::ffi::c_void;

use ember_core::ember_gfx::{AssetStore, Frame3d, Mat3, MeshId, Range, RenderList, Vec4, Wrap};
use ember_core::{Color, Engine};
use ember_mesh3d::cache::{self, MeshCache, Vertex};
use ember_mesh3d::scene::{self, Blend, Cull, Item, Scene};
use ember_mesh3d::skin;
use ember_quad2d::cache::{Gpu, TextureCache};
use ember_quad2d::draw::{Source, rgba32};
use ember_quad2d::texture::Layout;

use crate::sys::EvTexture;
use crate::sys::r3d::{self, DrawParams, SceneParams};
use crate::uniforms::{self, flag};

const SLOTS: usize = 8;
const ALIGN: usize = 16;
const MIN_SCRATCH: usize = 64 << 10;

#[repr(C, align(16))]
struct Program<T: ?Sized>(T);

static VERTEX: &Program<[u8]> = &Program(*include_bytes!("../shim/render3d_v.gxp"));
static FRAGMENT: [&Program<[u8]>; 4] = [
    &Program(*include_bytes!("../shim/render3d_f0.gxp")),
    &Program(*include_bytes!("../shim/render3d_f1.gxp")),
    &Program(*include_bytes!("../shim/render3d_f2.gxp")),
    &Program(*include_bytes!("../shim/render3d_f3.gxp")),
];

#[derive(Clone, Copy)]
struct Buffers {
    vertices: *mut Vertex,
    indices: *mut u32,
    count: u32,
}

struct Pool;

impl cache::Gpu for Pool {
    type Mesh = Buffers;
    type Index = u32;

    fn color(linear: Vec4) -> [u8; 4] {
        rgba32(Color {
            r: linear.x,
            g: linear.y,
            b: linear.z,
            a: linear.w,
        })
        .to_le_bytes()
    }

    fn create(
        &mut self,
        vertices: &[Vertex],
        indices: Option<&[u32]>,
        skinned: bool,
    ) -> Option<Buffers> {
        let v = if skinned {
            std::ptr::null_mut()
        } else {
            upload(vertices)?
        };
        let (i, count) = match indices {
            Some(indices) => (upload(indices), indices.len()),
            None => {
                let count = vertices.len() / 3 * 3;
                let order = alloc::<u32>(count).inspect(|&p| {
                    for i in 0..count {
                        // SAFETY: within the fresh allocation of `count` indices.
                        unsafe { p.add(i).write(i as u32) };
                    }
                });
                (order, count)
            }
        };
        let Some(i) = i else {
            // SAFETY: allocated just above, never handed to the GPU.
            unsafe { free(v) };
            return None;
        };
        Some(Buffers {
            vertices: v,
            indices: i,
            count: count as u32,
        })
    }

    fn free(&mut self, mesh: Buffers) {
        // SAFETY: allocated by `alloc`, dropped by the cache, and the GPU finished reading them (MeshCache frees only
        // before the frame's first draw of a mesh, and the GPU is idle when a frame begins).
        unsafe {
            free(mesh.vertices);
            free(mesh.indices);
        }
    }
}

fn alloc<T>(len: usize) -> Option<*mut T> {
    // SAFETY: a plain allocation.
    let p = unsafe { r3d::ev_r3d_alloc((size_of::<T>() * len).max(1) as u32) }.cast::<T>();
    (!p.is_null()).then_some(p)
}

unsafe fn free<T>(p: *mut T) {
    if !p.is_null() {
        // SAFETY: the caller's.
        unsafe { r3d::ev_r3d_free(p.cast()) };
    }
}

fn upload<T: Copy>(data: &[T]) -> Option<*mut T> {
    let p = alloc::<T>(data.len())?;
    // SAFETY: a fresh allocation of `data.len()` values, aligned for them.
    unsafe { p.copy_from_nonoverlapping(data.as_ptr(), data.len()) };
    Some(p)
}

type SkinKey = (u64, Option<(u32, u32)>);

struct Scratch {
    block: *mut u8,
    size: usize,
    used: usize,
    retired: Vec<*mut u8>,
    skinned: HashMap<SkinKey, *mut Vertex>,
    warned_full: bool,
}

impl Scratch {
    fn new() -> Self {
        Self {
            block: std::ptr::null_mut(),
            size: 0,
            used: 0,
            retired: Vec::new(),
            skinned: HashMap::new(),
            warned_full: false,
        }
    }

    fn begin_frame(&mut self) {
        for p in self.retired.drain(..) {
            // SAFETY: an old block; the previous frame's draws from it are done.
            unsafe { free(p) };
        }
        self.used = 0;
        self.skinned.clear();
    }

    fn take(&mut self, len: usize) -> Option<&mut [Vertex]> {
        if len == 0 {
            return Some(&mut []);
        }
        let bytes = (len * size_of::<Vertex>()).next_multiple_of(ALIGN);
        if self.used + bytes > self.size {
            let size = (self.used + bytes).next_power_of_two().max(MIN_SCRATCH);
            let Some(block) = alloc::<u8>(size) else {
                if !std::mem::replace(&mut self.warned_full, true) {
                    log::warn!(
                        "render3d: no memory for {size} bytes of skinned vertices, skinned meshes are left out"
                    );
                }
                return None;
            };
            // SAFETY: `size` bytes; zeroed once so that the block holds vertices.
            unsafe { std::ptr::write_bytes(block, 0, size) };
            if !self.block.is_null() {
                self.retired.push(self.block);
            }
            (self.block, self.size, self.used) = (block, size, 0);
        }
        // SAFETY: `used + bytes` is within the block, `used` a multiple of ALIGN, and no earlier take of this frame
        // overlaps it.
        let out = unsafe {
            std::slice::from_raw_parts_mut(self.block.add(self.used).cast::<Vertex>(), len)
        };
        self.used += bytes;
        Some(out)
    }

    fn skin(
        &mut self,
        id: MeshId,
        bind_pose: &[Vertex],
        skin: Option<Range>,
        list: &RenderList,
        assets: &AssetStore,
    ) -> Option<*mut Vertex> {
        let key = (id.0, skin.map(|r| (r.start, r.count)));
        if let Some(&p) = self.skinned.get(&key) {
            return Some(p);
        }
        let joints = match skin {
            Some(r) => Some((
                assets.meshes.get(id)?,
                list.joint_matrices
                    .get(r.start as usize..(r.start as usize).checked_add(r.count as usize)?)?,
            )),
            None => None,
        };
        let out = self.take(bind_pose.len())?;
        match joints {
            Some((mesh, joints)) => skin::skin(mesh, bind_pose, joints, out),
            None => out.copy_from_slice(bind_pose),
        }
        let p = out.as_mut_ptr();
        self.skinned.insert(key, p);
        Some(p)
    }
}

pub struct Renderer3d {
    meshes: MeshCache<Buffers>,
    scene: Scene,
    scratch: Scratch,
    drawn: u64,
    logged: bool,
    failed: u32,
    failed_peak: u32,
}

pub fn clear_color(engine: &Engine) -> Option<u32> {
    let c = scene_list(engine)?.settings.clear_color;
    Some(rgba32(Color {
        r: c.x,
        g: c.y,
        b: c.z,
        a: c.w,
    }))
}

fn scene_list(engine: &Engine) -> Option<&RenderList> {
    engine
        .services
        .get::<Frame3d>()
        .filter(|f| f.active && f.main_enabled)
        .map(|f| &f.main)
}

impl Renderer3d {
    pub fn new() -> Option<Self> {
        let fragment = FRAGMENT.map(|p| p.0.as_ptr().cast::<c_void>());
        // SAFETY: once, with GXM up; the programs are statics, which GXM may read for good.
        if unsafe { r3d::ev_r3d_init(VERTEX.0.as_ptr().cast(), fragment.as_ptr()) } == 0 {
            log::error!(
                "render3d: the shaders did not load or there is no memory for meshes, the 3D scene is not drawn"
            );
            return None;
        }
        Some(Self {
            meshes: MeshCache::default(),
            scene: Scene::default(),
            scratch: Scratch::new(),
            drawn: 0,
            logged: false,
            failed: 0,
            failed_peak: 0,
        })
    }

    pub fn draw<G: Gpu<Texture = *mut EvTexture>>(
        &mut self,
        engine: &Engine,
        gpu: &mut G,
        textures: &mut TextureCache<*mut EvTexture>,
        white: (*mut EvTexture, Layout),
        aspect: f32,
    ) {
        self.scratch.begin_frame();
        let assets = &engine.assets;
        self.meshes.begin_frame(&mut Pool, assets);
        if let Some(list) = scene_list(engine) {
            self.draw_scene(list, assets, gpu, textures, white, aspect);
        }
        self.meshes.end_frame();
    }

    fn draw_scene<G: Gpu<Texture = *mut EvTexture>>(
        &mut self,
        list: &RenderList,
        assets: &AssetStore,
        gpu: &mut G,
        textures: &mut TextureCache<*mut EvTexture>,
        white: (*mut EvTexture, Layout),
        aspect: f32,
    ) {
        scene::collect(list, assets, aspect, SLOTS, &mut self.scene);
        let camera = self.scene.camera;
        let mut params = SceneParams {
            projection: [
                uniforms::opengl_depth(camera.projection),
                uniforms::far_layer(camera.projection),
            ]
            .map(|m| m.to_cols_array()),
            lights: [[0.0; 4]; 24],
            scene: uniforms::scene(&self.scene, &list.settings),
            tone: uniforms::tone(&list.settings),
        };
        for (slot, light) in params
            .lights
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .zip(&self.scene.lights.lights)
        {
            *slot = uniforms::light(light, camera.view);
        }
        // SAFETY: GXM is up and a frame is open; the shim copies the values.
        unsafe { r3d::ev_r3d_begin(&params) };
        let mut drawn = 0;
        self.failed = 0;
        for i in 0..self.scene.items.len() {
            let item = self.scene.items[i];
            drawn += u32::from(self.draw_item(&item, list, assets, gpu, textures, white));
        }
        // SAFETY: closes ev_r3d_begin.
        unsafe { r3d::ev_r3d_end() };
        self.drawn += u64::from(drawn);
        if self.failed > self.failed_peak {
            self.failed_peak = self.failed;
            log::warn!(
                "render3d: {} draws left out this frame, GXM had no room for their uniforms or programs",
                self.failed
            );
        }
        if !std::mem::replace(&mut self.logged, true) {
            let s = &self.scene;
            let (used, _, size) = pool_memory();
            log::info!(
                "render3d: first scene: {drawn} of {} items drawn, {} culled, {} lines or points left out, {} lights ({} left out); meshes {} KiB of {} KiB",
                s.items.len(),
                s.culled,
                s.skipped,
                s.lights.lights.len(),
                s.lights.dropped,
                used / 1024,
                size / 1024
            );
        }
    }

    fn draw_item<G: Gpu<Texture = *mut EvTexture>>(
        &mut self,
        item: &Item,
        list: &RenderList,
        assets: &AssetStore,
        gpu: &mut G,
        textures: &mut TextureCache<*mut EvTexture>,
        white: (*mut EvTexture, Layout),
    ) -> bool {
        let Some((buffers, bind_pose)) = self.meshes.get(&mut Pool, assets, item.mesh) else {
            return false;
        };
        let model_view = self.scene.camera.view * item.world;
        let normal = Mat3::from_mat4(model_view);
        if buffers.count == 0 || normal.determinant().abs() < 1e-12 {
            return false;
        }
        let normal = normal.inverse().transpose();
        let vertices = if bind_pose.is_empty() {
            buffers.vertices
        } else {
            match self
                .scratch
                .skin(item.mesh, bind_pose, item.skin, list, assets)
            {
                Some(v) => v,
                None => return false,
            }
        };
        let s = &item.surface;
        let texture = s.texture.and_then(|id| {
            Some((
                textures.get(gpu, assets, &[], Source::Texture(id.0))?,
                assets.textures.get(id)?.sampler,
            ))
        });
        let ((texture, layout), wrap) = match texture {
            Some(((tex, layout), sampler)) => {
                let mode = |wrap, image, side| match uniforms::wrap(wrap, image, side) {
                    Wrap::Repeat => r3d::WRAP_REPEAT,
                    Wrap::MirrorRepeat => r3d::WRAP_MIRROR,
                    Wrap::ClampToEdge => r3d::WRAP_CLAMP,
                };
                (
                    (tex, layout),
                    [
                        mode(sampler.wrap_u, layout.image_width, layout.width),
                        mode(sampler.wrap_v, layout.image_height, layout.height),
                    ],
                )
            }
            None => (white, [r3d::WRAP_CLAMP; 2]),
        };
        let mut params = DrawParams {
            vertex: uniforms::draw(model_view, normal, s, layout.uv(1.0, 1.0)),
            material: uniforms::material(s),
            vertices,
            indices: buffers.indices,
            count: buffers.count,
            texture,
            blend: match s.blend {
                Blend::Opaque => r3d::BLEND_OPAQUE,
                Blend::Alpha => r3d::BLEND_ALPHA,
                Blend::Premultiplied => r3d::BLEND_PREMULTIPLIED,
                Blend::Additive => r3d::BLEND_ADDITIVE,
                Blend::Multiply => r3d::BLEND_MULTIPLY,
            },
            cull: r3d::CULL_BACK,
            depth: (u8::from(s.depth_test) * r3d::DEPTH_TEST)
                | (u8::from(s.depth_write) * r3d::DEPTH_WRITE),
            far: u8::from(s.far),
            wrap,
        };
        let mut drawn = false;
        for &(cull, flip) in uniforms::passes(s) {
            params.cull = match cull {
                Cull::Back => r3d::CULL_BACK,
                Cull::Front => r3d::CULL_FRONT,
                Cull::None => r3d::CULL_NONE,
            };
            params.material[2][0] = flag(flip);
            // SAFETY: the buffers and texture stay alive until the GPU has finished the frame.
            let ok = unsafe { r3d::ev_r3d_draw(&params) } != 0;
            self.failed += u32::from(!ok);
            drawn |= ok;
        }
        drawn
    }
}

fn pool_memory() -> (u32, u32, u32) {
    let (mut used, mut peak, mut size) = (0, 0, 0);
    // SAFETY: fills the three.
    unsafe { r3d::ev_r3d_memory(&mut used, &mut peak, &mut size) };
    (used, peak, size)
}

impl Drop for Renderer3d {
    fn drop(&mut self) {
        let (_, peak, size) = pool_memory();
        log::info!(
            "render3d: {} items drawn; meshes at most {} KiB of {} KiB",
            self.drawn,
            peak / 1024,
            size / 1024
        );
    }
}
