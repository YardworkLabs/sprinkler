use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::cache::{Filtering, Format, Gpu, TextureCache};
use crate::cut::Grid;
use crate::mesh_cache::{self as cache, MeshCache, Vertex};
use crate::skin;
use ember_core::ember_gfx::{
    AssetStore, Frame3d, Mat3, Mat4, MeshId, Range, RenderList, Sampler, TextureId, Vec2, Vec3,
    Vec4, Wrap,
};
use ember_core::{Color, Engine};
use ember_mesh3d::light::{self, Cone, Kind, Light};
use ember_mesh3d::scene::{self, Blend, Cull, Item, Scene};
use ember_quad2d::draw::{Source, rgba32};
use ember_quad2d::texture::{Layout, Tiles, srgb_encode};

use crate::lighting::{self, DistanceLut, Lut, Slot};
use crate::sys::r3d::{self, DrawParams, LightParams, SceneParams};
use crate::sys::{self, C3dTex};

const SLOTS: usize = 8;
const ASPECT: f32 = crate::WINDOW_WIDTH as f32 / crate::WINDOW_HEIGHT as f32;
const STATS_EVERY: u64 = 300;
const FAR_DEPTH: f32 = 1.0 / (1 << 20) as f32;

const SHADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/render3d.shbin"));

#[derive(Clone, Copy)]
struct Buffers {
    vertices: *mut Vertex,
    indices: *mut u16,
    count: u32,
    vertex_count: u32,
}

const WARM_TIME: Duration = Duration::from_millis(3);
const STAGING: usize = 64 << 10;
const COPY_UNIT: usize = 16;
const PART_VERTICES: usize = STAGING / size_of::<Vertex>() / 4 * 4;
const _: () = assert!(
    (cache::SLICE * size_of::<Vertex>()).is_multiple_of(COPY_UNIT)
        && (PART_VERTICES * size_of::<Vertex>()).is_multiple_of(COPY_UNIT)
);

struct MeshMemory {
    staging: *mut u8,
    half: usize,
    part: (*mut u8, usize),
}

impl MeshMemory {
    fn part<T>(&mut self, base: *mut T, start: usize, len: usize) -> &mut [T] {
        self.half ^= 1;
        // SAFETY: `start` is within the allocation of `len` values at `base`.
        self.part = (unsafe { base.add(start) }.cast(), size_of::<T>());
        // SAFETY: a half of the staging buffer, `STAGING` bytes and aligned for any vertex or index, which the
        // GPU no longer reads, because `written` waits for its copy.
        unsafe { std::slice::from_raw_parts_mut(self.staging.add(self.half * STAGING).cast(), len) }
    }

    fn read<T>(&mut self, base: *mut T, start: usize, len: usize) -> &[T] {
        self.part(base, start, len);
        let (from, size) = self.part;
        let bytes = (len * size).next_multiple_of(COPY_UNIT) as u32;
        // SAFETY: whole copy units of the mesh memory, which mesh_alloc rounded up to them, and the half that `part`
        // picked. The mesh is written, nothing writes it again before it is freed, and the call returns once the copy
        // is done. The CPU then drops what it had cached of that half.
        unsafe {
            let to = self.staging.add(self.half * STAGING);
            r3d::C3D_SyncTextureCopy(from.cast(), 0, to.cast(), 0, bytes, r3d::TRANSFER_RAW_COPY);
            r3d::GSPGPU_InvalidateDataCache(to.cast(), bytes);
            std::slice::from_raw_parts(to.cast(), len)
        }
    }
}

impl cache::Gpu for MeshMemory {
    type Mesh = Buffers;
    type Index = u16;

    fn color(linear: Vec4) -> [u8; 4] {
        rgba32(Color {
            r: linear.x,
            g: linear.y,
            b: linear.z,
            a: linear.w,
        })
        .to_le_bytes()
    }

    fn linear(color: [u8; 4]) -> Vec4 {
        cache::unpack_color(color)
    }

    fn create(
        &mut self,
        vertices: usize,
        indices: Option<usize>,
        skinned: bool,
    ) -> Option<Buffers> {
        let count = u32::try_from(indices.unwrap_or(vertices / 3 * 3)).ok()?;
        let vertices = if skinned { 0 } else { vertices };
        let vertex_count = u32::try_from(vertices).ok()?;
        let v = if skinned {
            std::ptr::null_mut()
        } else {
            mesh_alloc::<Vertex>(vertices)?
        };
        let i = match indices {
            Some(len) => match mesh_alloc::<u16>(len) {
                Some(i) => i,
                None => {
                    // SAFETY: allocated just above, never handed to the GPU.
                    unsafe { free(v) };
                    return None;
                }
            },
            None => std::ptr::null_mut(),
        };
        Some(Buffers {
            vertices: v,
            indices: i,
            count,
            vertex_count,
        })
    }

    fn vertices(&mut self, mesh: Buffers, start: usize) -> &mut [Vertex] {
        self.part(
            mesh.vertices,
            start,
            (mesh.vertex_count as usize - start).min(PART_VERTICES),
        )
    }

    fn indices(&mut self, mesh: Buffers, start: usize) -> &mut [u16] {
        self.part(
            mesh.indices,
            start,
            (mesh.count as usize - start).min(STAGING / size_of::<u16>()),
        )
    }

    fn written(&mut self, _: Buffers, len: usize) {
        let (to, size) = self.part;
        let bytes = len * size;
        // SAFETY: the half `part` handed out, and the mesh memory it goes to, which mesh_alloc rounded up to
        // whole copy units. The copy starts on one too, because slices and parts are whole units long. Meshes are
        // written before the frame begins, and the call returns once the copy is done.
        unsafe {
            let from = self.staging.add(self.half * STAGING);
            r3d::GSPGPU_FlushDataCache(from.cast(), bytes as u32);
            r3d::C3D_SyncTextureCopy(
                from.cast(),
                0,
                to.cast(),
                0,
                bytes.next_multiple_of(COPY_UNIT) as u32,
                r3d::TRANSFER_RAW_COPY,
            );
        }
    }

    fn counts(&self, mesh: Buffers) -> (usize, usize) {
        let indices = if mesh.indices.is_null() {
            0
        } else {
            mesh.count as usize
        };
        (mesh.vertex_count as usize, indices)
    }

    fn read_vertices(&mut self, mesh: Buffers, start: usize) -> &[Vertex] {
        self.read(
            mesh.vertices,
            start,
            (mesh.vertex_count as usize - start).min(PART_VERTICES),
        )
    }

    fn read_indices(&mut self, mesh: Buffers, start: usize) -> &[u16] {
        self.read(
            mesh.indices,
            start,
            (mesh.count as usize - start).min(STAGING / size_of::<u16>()),
        )
    }

    fn free(&mut self, mesh: Buffers) {
        // SAFETY: allocated by `create` and dropped by the cache. The GPU may still be drawing the last frame
        // from them, but whatever reuses the memory writes it only after that: a copy waits for the GPU, and
        // a texture or posed vertices are written in the frame, which begins once the last one is drawn.
        unsafe {
            free(mesh.vertices);
            free(mesh.indices);
        }
    }
}

fn within(time: &mut Duration, work: impl FnOnce(&mut dyn FnMut() -> bool)) {
    let start = Instant::now();
    let limit = *time;
    work(&mut || start.elapsed() < limit);
    *time = limit.saturating_sub(start.elapsed());
}

fn alloc<T>(len: usize) -> Option<*mut T> {
    let size = size_of::<T>().checked_mul(len.max(1))?;
    // SAFETY: a plain allocation.
    let p = unsafe { r3d::linearAlloc(size) }.cast::<T>();
    (!p.is_null()).then_some(p)
}

fn mesh_alloc<T>(len: usize) -> Option<*mut T> {
    let size = size_of::<T>()
        .checked_mul(len.max(1))?
        .next_multiple_of(COPY_UNIT);
    // SAFETY: plain allocations, and a flush of the one in linear memory.
    let p = unsafe {
        let p = r3d::vramAlloc(size);
        if p.is_null() {
            let p = r3d::linearAlloc(size);
            if !p.is_null() {
                r3d::GSPGPU_FlushDataCache(p, size as u32);
            }
            p
        } else {
            p
        }
    };
    (!p.is_null()).then_some(p.cast())
}

fn in_vram<T>(p: *const T) -> bool {
    (p as usize).wrapping_sub(r3d::VRAM) < r3d::VRAM_SIZE
}

unsafe fn free<T>(p: *mut T) {
    // SAFETY: the caller's.
    unsafe {
        if in_vram(p) {
            r3d::vramFree(p.cast());
        } else if !p.is_null() {
            r3d::linearFree(p.cast());
        }
    }
}

fn flush<T>(data: &[T]) {
    // SAFETY: only reads the range.
    unsafe { r3d::GSPGPU_FlushDataCache(data.as_ptr().cast(), size_of_val(data) as u32) };
}

type SkinKey = (u64, Option<(u32, u32)>);

#[derive(Default)]
struct Transient {
    buffers: Vec<(*mut Vertex, usize)>,
    used: usize,
    skinned: HashMap<SkinKey, *mut Vertex>,
}

impl Transient {
    fn begin_frame(&mut self) {
        for (p, _) in self.buffers.drain(self.used..) {
            // SAFETY: allocated by `take`; the previous frame did not draw from it.
            unsafe { free(p) };
        }
        self.used = 0;
        self.skinned.clear();
    }

    fn take(&mut self, len: usize) -> Option<&mut [Vertex]> {
        match self.buffers[self.used..]
            .iter()
            .position(|&(_, size)| size >= len)
        {
            Some(i) => self.buffers.swap(self.used, self.used + i),
            None => {
                let p = alloc::<Vertex>(len)?;
                // SAFETY: room for `len` vertices; zeroed once so that every buffer holds vertices.
                unsafe { std::ptr::write_bytes(p, 0, len) };
                self.buffers.push((p, len));
                let last = self.buffers.len() - 1;
                self.buffers.swap(self.used, last);
            }
        }
        let (p, _) = self.buffers[self.used];
        self.used += 1;
        // SAFETY: at least `len` vertices, which this frame took only now and the previous one
        // left unused or the GPU has finished drawing.
        Some(unsafe { std::slice::from_raw_parts_mut(p, len) })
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
                let start = usize::try_from(r.start).ok()?;
                let end = start.checked_add(usize::try_from(r.count).ok()?)?;
                Some((assets.meshes.get(id)?, list.joint_matrices.get(start..end)?))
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

type SlotCache = Option<(Light, f32, Option<Slot>)>;

pub struct Renderer3d {
    meshes: MeshCache<Buffers>,
    memory: MeshMemory,
    scene: Scene,
    slots: Box<[SlotCache]>,
    lights: Vec<LightParams>,
    specular: HashMap<u8, Box<Lut>>,
    hemisphere: Option<(*mut C3dTex, [[u8; 4]; 16])>,
    transient: Transient,
    warm_time: Duration,
    warned_full: bool,
    warned_hemisphere: bool,
    warned_tiles: bool,
    frames: u64,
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

fn table_key(light: &Light) -> Light {
    let kind = match light.kind {
        Kind::Directional { .. } => Kind::Directional {
            to_light: Vec3::ZERO,
        },
        Kind::Local {
            range, decay, cone, ..
        } => Kind::Local {
            position: Vec3::ZERO,
            range,
            decay,
            cone: cone.map(|c| Cone {
                axis: Vec3::ZERO,
                ..c
            }),
        },
    };
    Light { kind, ..*light }
}

impl Renderer3d {
    pub fn new() -> Option<Self> {
        let words: &mut [u32] = Box::leak(
            SHADER
                .as_chunks::<4>()
                .0
                .iter()
                .map(|w| u32::from_le_bytes(*w))
                .collect(),
        );
        // SAFETY: after e3ds_init; the words outlive the shader.
        let step = unsafe { r3d::e3ds_r3d_init(words.as_mut_ptr(), size_of_val(words) as u32) };
        match step {
            0 => {}
            3 => {
                log::error!(
                    "render3d: the fragment lighting did not set up, the 3D scene is not drawn"
                );
                return None;
            }
            _ => {
                log::error!(
                    "render3d: the shader did not load (step {step}), the 3D scene is not drawn"
                );
                return None;
            }
        }
        let Some(staging) = alloc::<u8>(2 * STAGING) else {
            log::error!("render3d: no linear memory to stage meshes in, the 3D scene is not drawn");
            return None;
        };
        Some(Self {
            meshes: MeshCache::default(),
            memory: MeshMemory {
                staging,
                half: 0,
                part: (std::ptr::null_mut(), 0),
            },
            scene: Scene::default(),
            slots: (0..SLOTS).map(|_| None).collect(),
            lights: Vec::with_capacity(SLOTS),
            specular: HashMap::new(),
            hemisphere: None,
            transient: Transient::default(),
            warm_time: Duration::ZERO,
            warned_full: false,
            warned_hemisphere: false,
            warned_tiles: false,
            frames: 0,
        })
    }

    pub fn prepare<G: Gpu<Texture = *mut C3dTex>>(&mut self, engine: &mut Engine, gpu: &G) {
        self.meshes.begin_frame(&mut self.memory, &engine.assets);
        let start = Instant::now();
        match scene_list(engine) {
            Some(list) => scene::collect(list, &engine.assets, ASPECT, SLOTS, &mut self.scene),
            None => self.scene.items.clear(),
        }
        for item in &self.scene.items {
            let grid = match item.surface.texture {
                Some(id) => match engine.assets.textures.get(id) {
                    Some(data) => gpu.tiles(data).map(grid),
                    None => continue,
                },
                None => None,
            };
            self.meshes
                .restore(&mut self.memory, &mut engine.assets, item.mesh, grid);
            let assets = &engine.assets;
            if item.in_view {
                self.meshes.get(&mut self.memory, assets, item.mesh, grid);
            } else {
                self.meshes.warm(&mut self.memory, assets, item.mesh, grid);
            }
        }
        self.warm_time = WARM_TIME.saturating_sub(start.elapsed());
        within(&mut self.warm_time, |more| {
            self.meshes.advance(&mut self.memory, &engine.assets, more)
        });
    }

    pub fn draw<G: Gpu<Texture = *mut C3dTex>>(
        &mut self,
        engine: &Engine,
        gpu: &mut G,
        textures: &mut TextureCache<*mut C3dTex>,
        white: *mut C3dTex,
    ) {
        self.transient.begin_frame();
        if let Some(list) = scene_list(engine) {
            self.draw_scene(list, &engine.assets, gpu, textures, white);
        }
        within(&mut self.warm_time, |more| {
            textures.advance(gpu, &engine.assets, more)
        });
        self.meshes.end_frame();
    }

    pub fn release_meshes(&mut self, assets: &mut AssetStore) {
        self.meshes.release_uploaded(assets);
    }

    fn draw_scene<G: Gpu<Texture = *mut C3dTex>>(
        &mut self,
        list: &RenderList,
        assets: &AssetStore,
        gpu: &mut G,
        textures: &mut TextureCache<*mut C3dTex>,
        white: *mut C3dTex,
    ) {
        let scale = light::exposure_scale(&list.settings);
        let view = self.scene.camera.view;
        self.set_lights(view, scale);
        let Some(hemisphere_texture) = self.hemisphere(gpu, scale) else {
            if !std::mem::replace(&mut self.warned_hemisphere, true) {
                log::warn!(
                    "render3d: no memory for the hemisphere light's texture, the 3D scene is not drawn until there is"
                );
            }
            return;
        };
        let up = view.transform_vector3(Vec3::Y) * (15.0 / 32.0);
        let tilt = Mat4::from_cols(
            Vec4::new(0.0, -1.0, 0.0, 0.0),
            Vec4::new(1.0, 0.0, 0.0, 0.0),
            Vec4::Z,
            Vec4::new(0.0, 0.0, -1.0, 1.0),
        );
        let projection = rows(tilt * self.scene.camera.projection);
        let mut far_projection = projection;
        far_projection[2] = projection[3].map(|w| -FAR_DEPTH * w);
        let params = SceneParams {
            projection,
            far_projection,
            hemisphere: [up.x, up.y, up.z, 0.5],
            lights: self.lights.as_ptr(),
            light_count: self.lights.len() as u32,
            hemisphere_texture,
        };
        // SAFETY: the lights and their tables live in self until the next frame's set_lights.
        unsafe { r3d::e3ds_r3d_begin(&params) };
        let mut drawn = 0;
        for i in 0..self.scene.items.len() {
            let item = self.scene.items[i];
            if !item.in_view {
                self.warm_texture(&item, assets, gpu, textures);
                continue;
            }
            match self.draw_item(&item, list, assets, gpu, textures, view, scale) {
                Some(d) => drawn += u32::from(d),
                None => {
                    if !std::mem::replace(&mut self.warned_full, true) {
                        log::warn!(
                            "render3d: the GPU's command buffer is nearly full, the rest of the 3D scene is not drawn"
                        );
                    }
                    break;
                }
            }
        }
        // SAFETY: closes e3ds_r3d_begin; `white` is the renderer's live texture.
        unsafe { r3d::e3ds_r3d_end(white) };
        if cfg!(debug_assertions) && self.frames.is_multiple_of(STATS_EVERY) {
            let mut memory = sys::Memory::default();
            // SAFETY: plain queries.
            let (cpu, gpu) = unsafe {
                sys::e3ds_memory(&mut memory);
                (r3d::C3D_GetProcessingTime(), sys::C3D_GetDrawingTime())
            };
            let s = &self.scene;
            log::info!(
                "render3d: {drawn} of {} items drawn, {} culled, {} lines or points left out, {} lights ({} left out); last frame cpu {cpu:.2} ms, gpu {gpu:.2} ms; linear {} KiB free",
                s.items.len(),
                s.culled,
                s.skipped,
                s.lights.lights.len(),
                s.lights.dropped,
                memory.linear_free / 1024
            );
        }
        self.frames += 1;
    }

    fn set_lights(&mut self, view: Mat4, scale: f32) {
        self.lights.clear();
        for (i, light) in self.scene.lights.lights.iter().enumerate() {
            let cached = &mut self.slots[i];
            let key = table_key(light);
            if !matches!(cached, Some((l, s, _)) if *l == key && *s == scale) {
                *cached = Some((key, scale, Slot::new(light, scale)));
            }
            let Some((_, _, Some(slot))) = cached else {
                continue;
            };
            let (position, direction) = match light.kind {
                Kind::Directional { to_light } => (
                    view.transform_vector3(to_light)
                        .normalize_or(Vec3::Z)
                        .extend(0.0),
                    Vec3::ZERO,
                ),
                Kind::Local { position, cone, .. } => (
                    view.transform_point3(position).extend(1.0),
                    cone.map_or(Vec3::ZERO, |c| view.transform_vector3(c.axis)),
                ),
            };
            self.lights.push(LightParams {
                position: position.to_array(),
                direction: direction.to_array(),
                color: slot.color,
                spot: slot
                    .spot
                    .as_ref()
                    .map_or(std::ptr::null(), |l| l as *const Lut),
                distance: slot
                    .distance
                    .as_ref()
                    .map_or(std::ptr::null(), |l| l as *const DistanceLut),
            });
        }
    }

    fn hemisphere<G: Gpu<Texture = *mut C3dTex>>(
        &mut self,
        gpu: &mut G,
        scale: f32,
    ) -> Option<*mut C3dTex> {
        let texels = lighting::hemisphere_texels(self.scene.lights.hemisphere, scale);
        let layout = crate::texture::layout(16, 8);
        let tex = match self.hemisphere {
            Some((tex, old)) if old == texels => return Some(tex),
            Some((tex, _)) => tex,
            None => gpu.create(layout, Format::Rgba8, Filtering::LINEAR)?,
        };
        let pixels = (0..8)
            .flat_map(|_| texels.iter().flatten().copied())
            .collect();
        gpu.write_image(
            tex,
            layout,
            Format::Rgba8,
            &ember_core::ember_gfx::TextureData {
                width: 16,
                height: 8,
                pixels,
                ..Default::default()
            },
            0,
            0..layout.byte_len(),
        );
        self.hemisphere = Some((tex, texels));
        Some(tex)
    }

    fn warm_texture<G: Gpu<Texture = *mut C3dTex>>(
        &self,
        item: &Item,
        assets: &AssetStore,
        gpu: &mut G,
        textures: &mut TextureCache<*mut C3dTex>,
    ) {
        let Some(id) = item.surface.texture else {
            return;
        };
        let Some(tiles) = textures.tiles(&*gpu, assets, Source::Texture(id.0)) else {
            textures.warm(gpu, assets, id.0, 0);
            return;
        };
        for part in self.meshes.parts(item.mesh, grid(tiles)) {
            textures.warm(gpu, assets, id.0, part.tile);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_item<G: Gpu<Texture = *mut C3dTex>>(
        &mut self,
        item: &Item,
        list: &RenderList,
        assets: &AssetStore,
        gpu: &mut G,
        textures: &mut TextureCache<*mut C3dTex>,
        view: Mat4,
        scale: f32,
    ) -> Option<bool> {
        let Some((buffers, bind_pose, parts)) = self.meshes.cached(item.mesh) else {
            return Some(false);
        };
        let cut = !parts.is_empty();
        let model_view = view * item.world;
        let normal = Mat3::from_mat4(model_view);
        if buffers.count == 0 || normal.determinant().abs() < 1e-12 {
            return Some(false);
        }
        let normal = normal.inverse().transpose();
        let vertices = if bind_pose.is_empty() {
            buffers.vertices
        } else {
            match self
                .transient
                .skin(item.mesh, bind_pose, item.skin, list, assets)
            {
                Some(v) => v,
                None => return Some(false),
            }
        };
        let s = &item.surface;
        let tiled = match s.texture {
            Some(id) if cut => textures
                .tiles(&*gpu, assets, Source::Texture(id.0))
                .map(|tiles| (id, tiles)),
            _ => None,
        };
        let texture = match s.texture {
            Some(_) if tiled.is_some() => None,
            Some(id) => match self.texture(id, item.mesh, assets, gpu, textures) {
                Some(texture) => texture,
                None => return Some(false),
            },
            None => None,
        };
        let (texture, uv, wrap) = match texture {
            Some((tex, layout, sampler, tile)) => sampled(tex, layout, sampler, tile),
            None => (
                std::ptr::null_mut(),
                [1.0, 1.0, 0.0, 0.0],
                [r3d::WRAP_CLAMP; 2],
            ),
        };
        let encode = |c: Vec3| c.to_array().map(srgb_encode);
        let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        let packed = |[r, g, b]: [f32; 3]| byte(r) | byte(g) << 8 | byte(b) << 16 | 0xff << 24;
        let rgb = s.color.truncate();
        let albedo = if s.lit {
            rgb * (1.0 - s.metallic.clamp(0.0, 1.0))
        } else {
            rgb
        };
        let [r, g, b] = encode(albedo);
        let specular = if s.lit {
            packed(encode(
                Vec3::splat(0.04).lerp(rgb, s.metallic.clamp(0.0, 1.0)),
            ))
        } else {
            0
        };
        let mut params = DrawParams {
            model_view: rows(model_view),
            normal: [normal.row(0), normal.row(1), normal.row(2)].map(|r| r.extend(0.0).to_array()),
            color: [
                r / 255.0,
                g / 255.0,
                b / 255.0,
                s.color.w.clamp(0.0, 1.0) / 255.0,
            ],
            uv,
            specular,
            emissive: packed(encode(s.emissive * scale)),
            vertices,
            indices: buffers.indices,
            count: buffers.count,
            texture,
            specular_lut: if s.lit {
                self.specular_lut(s.roughness)
            } else {
                std::ptr::null()
            },
            blend: match s.blend {
                Blend::Opaque => r3d::BLEND_OPAQUE,
                Blend::Alpha => r3d::BLEND_ALPHA,
                Blend::Premultiplied => r3d::BLEND_PREMULTIPLIED,
                Blend::Additive => r3d::BLEND_ADDITIVE,
                Blend::Multiply => r3d::BLEND_MULTIPLY,
            },
            cull: match s.cull {
                Cull::Back => r3d::CULL_BACK_CCW,
                Cull::Front => r3d::CULL_FRONT_CCW,
                Cull::None => r3d::CULL_NONE,
            },
            depth: (u8::from(s.depth_test) * r3d::DEPTH_TEST)
                | (u8::from(s.depth_write) * r3d::DEPTH_WRITE),
            lit: u8::from(s.lit),
            alpha_ref: s
                .cutoff
                .map_or(0, |c| (c * 255.0).round().clamp(1.0, 255.0) as u8),
            wrap,
            vertex_colors: u8::from(s.vertex_colors),
            far: u8::from(s.far),
        };
        let Some((id, tiles)) = tiled else {
            // SAFETY: the buffers, textures and tables stay alive until the GPU has finished the frame.
            return (unsafe { r3d::e3ds_r3d_draw(&params) } != 0).then_some(true);
        };
        let (Some(data), Some((_, _, parts))) =
            (assets.textures.get(id), self.meshes.cached(item.mesh))
        else {
            return Some(false);
        };
        let mut textured = None;
        for part in parts {
            let tile = textures.tile(gpu, assets, id.0, part.tile);
            (params.texture, params.uv, params.wrap) = match tile {
                Some((tex, layout)) => {
                    sampled(tex, layout, data.sampler, Some(tiles.map(part.tile)))
                }
                None => (
                    std::ptr::null_mut(),
                    [1.0, 1.0, 0.0, 0.0],
                    [r3d::WRAP_CLAMP; 2],
                ),
            };
            // SAFETY: within the mesh's buffers, which hold `first + count` vertices or indices.
            unsafe {
                if buffers.indices.is_null() {
                    params.vertices = buffers.vertices.add(part.first as usize);
                } else {
                    params.indices = buffers.indices.add(part.first as usize);
                }
            }
            params.count = part.count;
            let light = textured == Some(!params.texture.is_null());
            textured = Some(!params.texture.is_null());
            // SAFETY: as above.
            let drawn = unsafe {
                if light {
                    r3d::e3ds_r3d_draw_part(&params)
                } else {
                    r3d::e3ds_r3d_draw(&params)
                }
            };
            if drawn == 0 {
                return None;
            }
        }
        Some(true)
    }

    #[allow(clippy::type_complexity)]
    fn texture<G: Gpu<Texture = *mut C3dTex>>(
        &mut self,
        id: TextureId,
        mesh: MeshId,
        assets: &AssetStore,
        gpu: &mut G,
        textures: &mut TextureCache<*mut C3dTex>,
    ) -> Option<Option<(*mut C3dTex, Layout, Sampler, Option<[f32; 4]>)>> {
        let Some(data) = assets.textures.get(id) else {
            return Some(None);
        };
        let source = Source::Texture(id.0);
        let Some(tiles) = textures.tiles(&*gpu, assets, source) else {
            return Some(
                textures
                    .get(gpu, assets, &[], source)
                    .map(|(tex, layout)| (tex, layout, data.sampler, None)),
            );
        };
        let holding = assets.meshes.get(mesh).and_then(|m| {
            let (low, high) = m
                .uv0
                .iter()
                .fold((Vec2::MAX, Vec2::MIN), |(low, high), &uv| {
                    (low.min(uv), high.max(uv))
                });
            tiles
                .holding([low.x, low.y, high.x, high.y])
                .filter(|_| !m.uv0.is_empty())
        });
        let Some((tile, map)) = holding else {
            if !std::mem::replace(&mut self.warned_tiles, true) {
                log::warn!(
                    "render3d: a skinned mesh samples {} across the edges of its tiles, or has no UVs: such meshes are not drawn",
                    data.name
                );
            }
            return None;
        };
        Some(
            textures
                .tile(gpu, assets, id.0, tile)
                .map(|(tex, layout)| (tex, layout, data.sampler, Some(map))),
        )
    }

    fn specular_lut(&mut self, roughness: f32) -> *const Lut {
        let step = (roughness.clamp(0.0, 1.0) * 31.0).round() as u8;
        &**self
            .specular
            .entry(step)
            .or_insert_with(|| Box::new(lighting::specular_lut(f32::from(step) / 31.0)))
    }
}

fn sampled(
    tex: *mut C3dTex,
    layout: Layout,
    sampler: Sampler,
    tile: Option<[f32; 4]>,
) -> (*mut C3dTex, [f32; 4], [u8; 2]) {
    let (u, v) = layout.uv(1.0, 1.0);
    let mode = |wrap: Wrap, image: u32, side: u32| match wrap {
        _ if image != side || tile.is_some() => r3d::WRAP_CLAMP,
        Wrap::Repeat => r3d::WRAP_REPEAT,
        Wrap::MirrorRepeat => r3d::WRAP_MIRROR,
        Wrap::ClampToEdge => r3d::WRAP_CLAMP,
    };
    let wrap = [
        mode(sampler.wrap_u, layout.image_width, layout.width),
        mode(sampler.wrap_v, layout.image_height, layout.height),
    ];
    let [su, sv, ou, ov] = tile.unwrap_or([1.0, 1.0, 0.0, 0.0]);
    (tex, [u * su, -v * sv, u * ou, 1.0 - v * ov], wrap)
}

fn grid(tiles: Tiles) -> Grid {
    Grid {
        size: Vec2::new(tiles.width as f32, tiles.height as f32),
        tile: Vec2::new(tiles.tile_width as f32, tiles.tile_height as f32),
        columns: tiles.columns(),
        rows: tiles.rows(),
    }
}

fn rows(m: Mat4) -> [[f32; 4]; 4] {
    [0, 1, 2, 3].map(|i| m.row(i).to_array())
}
