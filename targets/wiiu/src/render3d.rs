use std::collections::{HashMap, HashSet};

use ember_core::ember_gfx::{AssetStore, Frame3d, Mat3, MeshId, Range, RenderList, Vec4, Wrap};
use ember_core::{Color, Engine};
use ember_mesh3d::cache::{self, MeshCache, Vertex};
use ember_mesh3d::scene::{self, Blend, Cull, Item, Scene};
use ember_mesh3d::skin;
use ember_quad2d::cache::{Gpu, TextureCache};
use ember_quad2d::draw::{Source, rgba32};
use ember_quad2d::texture::Layout;

use crate::sys::EwiiuTexture;
use crate::sys::r3d::{self, DrawParams, SceneParams};
use crate::uniforms::{self, flag};

const SLOTS: usize = 8;
#[repr(C, align(4))]
struct WordAligned<T: ?Sized>(T);

static SHADER: &WordAligned<[u8]> = &WordAligned(*include_bytes!("../shim/render3d.gsh"));
const ALIGN: usize = 64;
const MIN_SCRATCH: usize = 64 << 10;

#[derive(Clone, Copy)]
struct Buffers {
    vertices: *mut Vertex,
    vertex_count: u32,
    indices: *mut u32,
    count: u32,
}

#[derive(Default)]
struct Mem2 {
    live: HashSet<*mut u8>,
}

impl cache::Gpu for Mem2 {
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
            self.upload(vertices)?
        };
        let (indices, count) = match indices {
            Some(indices) => match self.upload(indices) {
                Some(i) => (i, indices.len()),
                None => {
                    // SAFETY: allocated just above, never handed to the GPU.
                    unsafe { self.release(v) };
                    return None;
                }
            },
            None => (std::ptr::null_mut(), vertices.len() / 3 * 3),
        };
        Some(Buffers {
            vertices: v,
            vertex_count: vertices.len() as u32,
            indices,
            count: count as u32,
        })
    }

    fn free(&mut self, mesh: Buffers) {
        // SAFETY: allocated by `upload`, dropped by the cache, and the GPU finished reading them (MeshCache frees only
        // before the frame's first draw of a mesh, and the GPU is idle when a frame begins).
        unsafe {
            self.release(mesh.vertices);
            self.release(mesh.indices);
        }
    }
}

impl Mem2 {
    fn upload<T: Copy>(&mut self, data: &[T]) -> Option<*mut T> {
        let p = upload(data)?;
        self.live.insert(p.cast());
        Some(p)
    }

    unsafe fn release<T>(&mut self, p: *mut T) {
        self.live.remove(&p.cast());
        // SAFETY: the caller's.
        unsafe { free(p) };
    }
}

impl Drop for Mem2 {
    fn drop(&mut self) {
        for p in self.live.drain() {
            // SAFETY: allocated by `upload` and still held by the mesh cache, which is going away with the GPU idle.
            unsafe { free(p) };
        }
    }
}

fn alloc(bytes: usize) -> Option<*mut u8> {
    // SAFETY: a plain allocation.
    let p = unsafe { r3d::ewiiu_r3d_alloc(bytes.max(1) as u32) }.cast::<u8>();
    (!p.is_null()).then_some(p)
}

unsafe fn free<T>(p: *mut T) {
    if !p.is_null() {
        // SAFETY: the caller's.
        unsafe { r3d::ewiiu_r3d_free(p.cast()) };
    }
}

fn flush<T>(data: &[T]) {
    // SAFETY: only reads the range.
    unsafe { r3d::ewiiu_r3d_flush(data.as_ptr().cast(), size_of_val(data) as u32) };
}

fn upload<T: Copy>(data: &[T]) -> Option<*mut T> {
    let p = alloc(size_of_val(data))?.cast::<T>();
    // SAFETY: a fresh allocation of at least `data.len()` values, aligned for them, which the copy initializes.
    flush(unsafe {
        p.copy_from_nonoverlapping(data.as_ptr(), data.len());
        std::slice::from_raw_parts(p, data.len())
    });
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

impl Drop for Scratch {
    fn drop(&mut self) {
        self.begin_frame();
        // SAFETY: the current block; the GPU is idle once the renderer goes.
        unsafe { free(self.block) };
    }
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
        let bytes = len
            .checked_mul(size_of::<Vertex>())?
            .checked_next_multiple_of(ALIGN)?;
        let needed = self.used.checked_add(bytes)?;
        if needed > self.size {
            let size = needed.checked_next_power_of_two()?.max(MIN_SCRATCH);
            let Some(block) = alloc(size) else {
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
            Some(r) => {
                let start = r.start as usize;
                let joints = list
                    .joint_matrices
                    .get(start..start.checked_add(r.count as usize)?)?;
                Some((assets.meshes.get(id)?, joints))
            }
            None => None,
        };
        let out = self.take(bind_pose.len())?;
        match joints {
            Some((mesh, joints)) => skin::skin(mesh, bind_pose, joints, out),
            None => out.copy_from_slice(bind_pose),
        }
        flush(out);
        let p = out.as_mut_ptr();
        self.skinned.insert(key, p);
        Some(p)
    }
}

pub struct Renderer3d {
    meshes: MeshCache<Buffers>,
    mem2: Mem2,
    scene: Scene,
    scratch: Scratch,
    drawn: u64,
    logged: bool,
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
        // SAFETY: once, with GX2 up; the loader copies what it keeps, and Drop frees it.
        if !unsafe { r3d::ewiiu_r3d_init(SHADER.0.as_ptr().cast()) } {
            log::error!("render3d: the shaders did not load, the 3D scene is not drawn");
            return None;
        }
        Some(Self {
            meshes: MeshCache::default(),
            mem2: Mem2::default(),
            scene: Scene::default(),
            scratch: Scratch::new(),
            drawn: 0,
            logged: false,
        })
    }

    pub fn draw<G: Gpu<Texture = *mut EwiiuTexture>>(
        &mut self,
        engine: &Engine,
        gpu: &mut G,
        textures: &mut TextureCache<*mut EwiiuTexture>,
        white: (*mut EwiiuTexture, Layout),
        aspect: f32,
    ) {
        self.scratch.begin_frame();
        let assets = &engine.assets;
        self.meshes.begin_frame(&mut self.mem2, assets);
        if let Some(list) = scene_list(engine) {
            self.draw_scene(list, assets, gpu, textures, white, aspect);
        }
        self.meshes.end_frame();
    }

    fn draw_scene<G: Gpu<Texture = *mut EwiiuTexture>>(
        &mut self,
        list: &RenderList,
        assets: &AssetStore,
        gpu: &mut G,
        textures: &mut TextureCache<*mut EwiiuTexture>,
        white: (*mut EwiiuTexture, Layout),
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
            lights: [[0.0; 4]; 32],
            scene: uniforms::scene(&self.scene, &list.settings),
        };
        for (slot, light) in params
            .lights
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(&self.scene.lights.lights)
        {
            *slot = uniforms::light(light, camera.view);
        }
        // SAFETY: GX2 is up and a frame is open; the shim copies the values into the command buffer.
        unsafe { r3d::ewiiu_r3d_begin(&params) };
        let mut drawn = 0;
        for i in 0..self.scene.items.len() {
            let item = self.scene.items[i];
            drawn += u32::from(self.draw_item(&item, list, assets, gpu, textures, white));
        }
        // SAFETY: closes ewiiu_r3d_begin.
        unsafe { r3d::ewiiu_r3d_end() };
        self.drawn += u64::from(drawn);
        if !std::mem::replace(&mut self.logged, true) {
            let s = &self.scene;
            log::info!(
                "render3d: first scene: {drawn} of {} items drawn, {} culled, {} lines or points left out, {} lights ({} left out)",
                s.items.len(),
                s.culled,
                s.skipped,
                s.lights.lights.len(),
                s.lights.dropped
            );
        }
    }

    fn draw_item<G: Gpu<Texture = *mut EwiiuTexture>>(
        &mut self,
        item: &Item,
        list: &RenderList,
        assets: &AssetStore,
        gpu: &mut G,
        textures: &mut TextureCache<*mut EwiiuTexture>,
        white: (*mut EwiiuTexture, Layout),
    ) -> bool {
        let Some((buffers, bind_pose)) = self.meshes.get(&mut self.mem2, assets, item.mesh) else {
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
        let (u, v) = layout.uv(1.0, 1.0);
        let model_view = model_view.to_cols_array_2d();
        let normal = normal.to_cols_array_2d().map(|c| [c[0], c[1], c[2], 0.0]);
        let mut params = DrawParams {
            vertex: [
                model_view[0],
                model_view[1],
                model_view[2],
                model_view[3],
                normal[0],
                normal[1],
                normal[2],
                s.color.to_array(),
                [u, v, flag(s.vertex_colors), 0.0],
            ],
            material: uniforms::material(s),
            vertices,
            indices: buffers.indices,
            vertex_count: buffers.vertex_count,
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
        for &(cull, flip) in uniforms::passes(s) {
            params.cull = match cull {
                Cull::Back => r3d::CULL_BACK,
                Cull::Front => r3d::CULL_FRONT,
                Cull::None => r3d::CULL_NONE,
            };
            params.material[2][0] = flag(flip);
            // SAFETY: the buffers and texture stay alive until the GPU has finished the frame.
            unsafe { r3d::ewiiu_r3d_draw(&params) };
        }
        true
    }
}

impl Drop for Renderer3d {
    fn drop(&mut self) {
        log::info!("render3d: {} items drawn", self.drawn);
        // SAFETY: GX2 is still up (the renderer goes before `sys::Gfx`) and idle between frames.
        unsafe { r3d::ewiiu_r3d_shutdown() };
    }
}
