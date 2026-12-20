use std::alloc::{self, Layout};
use std::collections::HashMap;

use ember_core::ember_gfx::{
    AssetStore, Frame3d, HemisphereLight, Mat3, Mat4, RenderList, TextureData, Vec3, Vec4, Wrap,
};
use ember_core::{Color, Engine};
use ember_mesh3d::cache::{self, MeshCache, Vertex};
use ember_mesh3d::light::{self, Cone, Kind, Light};
use ember_mesh3d::scene::{self, Blend, Cull, Item, Scene};
use ember_mesh3d::skin;
use ember_quad2d::cache::{Format, Gpu, TextureCache};
use ember_quad2d::draw::{Source, rgba32};
use ember_quad2d::texture::srgb_encode;

use crate::lighting::{self, GxLight};
use crate::mesh;
use crate::sys::Texture;
use crate::sys::r3d;

const SLOTS: usize = 8;
const FAR_DEPTH: f32 = 1.0 / (1 << 20) as f32;
const SUN_DISTANCE: f32 = 1.0e9;
const ALIGN: usize = 32;

#[derive(Clone, Copy)]
struct Buffer<T> {
    ptr: *mut T,
    len: usize,
}

impl<T: Copy> Buffer<T> {
    fn layout(len: usize) -> Option<Layout> {
        Layout::array::<T>(len.max(1)).ok()?.align_to(ALIGN).ok()
    }

    fn new(len: usize) -> Option<Self> {
        let layout = Self::layout(len)?;
        u32::try_from(layout.size()).ok()?;
        // SAFETY: a layout of at least one byte.
        let ptr = unsafe { alloc::alloc_zeroed(layout) }.cast::<T>();
        (!ptr.is_null()).then_some(Self { ptr, len })
    }

    fn upload(data: &[T]) -> Option<Self> {
        let buffer = Self::new(data.len())?;
        // SAFETY: a fresh allocation of `data.len()` values.
        unsafe {
            buffer
                .ptr
                .copy_from_nonoverlapping(data.as_ptr(), data.len())
        };
        buffer.flush(data.len());
        Some(buffer)
    }

    fn flush(&self, len: usize) {
        // SAFETY: only reads the range, which lies in the buffer.
        unsafe {
            r3d::ewii_r3d_flush(self.ptr.cast(), (size_of::<T>() * len.min(self.len)) as u32)
        };
    }

    unsafe fn free(self) {
        let layout = Self::layout(self.len).expect("`new` made this layout");
        // SAFETY: allocated by `new` with this layout.
        unsafe { alloc::dealloc(self.ptr.cast(), layout) };
    }
}

#[derive(Clone, Copy)]
struct Mesh {
    vertices: Option<Buffer<Vertex>>,
    list: Option<Buffer<u8>>,
}

#[derive(Default)]
struct MainMemory {
    live: HashMap<*mut u8, Mesh>,
}

impl Drop for MainMemory {
    fn drop(&mut self) {
        for (_, mesh) in self.live.drain() {
            // SAFETY: allocated by `create` and still held by the mesh cache, which goes with GX idle.
            unsafe { mesh.free() };
        }
    }
}

impl Mesh {
    unsafe fn free(self) {
        // SAFETY: as the caller promises.
        unsafe {
            if let Some(vertices) = self.vertices {
                vertices.free();
            }
            if let Some(list) = self.list {
                list.free();
            }
        }
    }
}

impl cache::Gpu for MainMemory {
    type Mesh = Mesh;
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

    fn create(
        &mut self,
        vertices: &[Vertex],
        indices: Option<&[u16]>,
        skinned: bool,
    ) -> Option<Mesh> {
        const NOTHING: Mesh = Mesh {
            vertices: None,
            list: None,
        };
        let Some((vertices, list)) = mesh::triangles(vertices, indices, skinned) else {
            log::warn!(
                "render3d: a mesh of {} vertices without indices passes GX's 16-bit indices, not drawn",
                vertices.len()
            );
            return Some(NOTHING);
        };
        if list.is_empty() {
            return Some(NOTHING);
        }
        let list = Buffer::upload(&list)?;
        let vertices = if skinned {
            None
        } else {
            let Some(vertices) = Buffer::upload(&vertices) else {
                // SAFETY: allocated just above, never handed to GX.
                unsafe { list.free() };
                return None;
            };
            Some(vertices)
        };
        let mesh = Mesh {
            vertices,
            list: Some(list),
        };
        self.live.insert(list.ptr, mesh);
        Some(mesh)
    }

    fn free(&mut self, mesh: Mesh) {
        if let Some(list) = mesh.list {
            self.live.remove(&list.ptr);
        }
        // SAFETY: allocated by `create`, dropped by the cache, and GX has finished reading them (MeshCache frees only
        // before the frame's first draw of a mesh).
        unsafe { mesh.free() };
    }
}

type SkinKey = (u64, Option<(u32, u32)>);

#[derive(Default)]
struct Transient {
    buffers: Vec<Buffer<Vertex>>,
    used: usize,
    skinned: HashMap<SkinKey, *const Vertex>,
}

impl Drop for Transient {
    fn drop(&mut self) {
        for buffer in self.buffers.drain(..) {
            // SAFETY: allocated by `Buffer::new`; GX is idle once the renderer goes.
            unsafe { buffer.free() };
        }
    }
}

impl Transient {
    fn begin_frame(&mut self) {
        for buffer in self.buffers.drain(self.used..) {
            // SAFETY: the previous frame did not draw from it.
            unsafe { buffer.free() };
        }
        self.used = 0;
        self.skinned.clear();
    }

    fn take(&mut self, len: usize) -> Option<Buffer<Vertex>> {
        match self.buffers[self.used..].iter().position(|b| b.len >= len) {
            Some(i) => self.buffers.swap(self.used, self.used + i),
            None => {
                self.buffers.push(Buffer::new(len)?);
                let last = self.buffers.len() - 1;
                self.buffers.swap(self.used, last);
            }
        }
        self.used += 1;
        Some(self.buffers[self.used - 1])
    }

    fn skin(
        &mut self,
        item: &Item,
        bind_pose: &[Vertex],
        list: &RenderList,
        assets: &AssetStore,
    ) -> Option<*const Vertex> {
        let key = (item.mesh.0, item.skin.map(|r| (r.start, r.count)));
        if let Some(&p) = self.skinned.get(&key) {
            return Some(p);
        }
        let joints = match item.skin {
            Some(_) => Some((
                assets.meshes.get(item.mesh)?,
                item.palette(&list.joint_matrices),
            )),
            None => None,
        };
        let buffer = self.take(bind_pose.len())?;
        // SAFETY: zeroed vertices, at least as many as the bind pose, that this frame took only now and the previous
        // one left unused or GX has finished drawing.
        let out = unsafe { std::slice::from_raw_parts_mut(buffer.ptr, bind_pose.len()) };
        match joints {
            Some((mesh, joints)) => skin::skin(mesh, bind_pose, joints, out),
            None => out.copy_from_slice(bind_pose),
        }
        buffer.flush(bind_pose.len());
        self.skinned.insert(key, buffer.ptr);
        Some(buffer.ptr)
    }
}

type SlotCache = Option<(Light, f32, Option<GxLight>)>;

#[derive(Default)]
pub struct Renderer3d {
    memory: MainMemory,
    meshes: MeshCache<Mesh>,
    scene: Scene,
    slots: [SlotCache; SLOTS],
    lights: Vec<r3d::Light>,
    hemisphere: Option<(*mut Texture, [[u8; 4]; 16])>,
    transient: Transient,
    warned_hemisphere: bool,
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

fn shape(light: &Light) -> Light {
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

fn projections(m: Mat4) -> ([[f32; 4]; 4], [[f32; 4]; 4], bool) {
    let mut p = [0, 1, 2, 3].map(|i| m.row(i).to_array());
    p[2] = std::array::from_fn(|i| p[2][i] - p[3][i]);
    let mut far = p;
    far[2] = p[3].map(|w| -FAR_DEPTH * w);
    (p, far, p[3] == [0.0, 0.0, 0.0, 1.0])
}

impl Renderer3d {
    pub fn draw<G: Gpu<Texture = *mut Texture>>(
        &mut self,
        engine: &Engine,
        gpu: &mut G,
        textures: &mut TextureCache<*mut Texture>,
        aspect: f32,
    ) {
        self.transient.begin_frame();
        let assets = &engine.assets;
        self.meshes.begin_frame(&mut self.memory, assets);
        if let Some(list) = scene_list(engine) {
            self.draw_scene(list, assets, gpu, textures, aspect);
        }
        self.meshes.end_frame();
    }

    fn draw_scene<G: Gpu<Texture = *mut Texture>>(
        &mut self,
        list: &RenderList,
        assets: &AssetStore,
        gpu: &mut G,
        textures: &mut TextureCache<*mut Texture>,
        aspect: f32,
    ) {
        scene::collect(list, assets, aspect, SLOTS, &mut self.scene);
        let scale = light::exposure_scale(&list.settings);
        let view = self.scene.camera.view;
        self.set_lights(view, scale);
        let hemisphere = match self.scene.lights.hemisphere {
            Some(h) => self.hemisphere(gpu, h, scale).unwrap_or_else(|| {
                if !std::mem::replace(&mut self.warned_hemisphere, true) {
                    log::warn!("render3d: no memory for the hemisphere light's texture, the scene goes without it until there is");
                }
                std::ptr::null_mut()
            }),
            None => std::ptr::null_mut(),
        };
        let (projection, far_projection, orthographic) = projections(self.scene.camera.projection);
        let params = r3d::Scene {
            projection,
            far_projection,
            lights: self.lights.as_ptr(),
            light_count: self.lights.len() as u32,
            hemisphere,
            orthographic: u8::from(orthographic),
        };
        // SAFETY: the parameters live for the call, which loads the lights into GX.
        unsafe { r3d::ewii_r3d_begin(&params) };
        let up = view.transform_vector3(Vec3::Y) * (15.0 / 32.0);
        let mut drawn = 0;
        for i in 0..self.scene.items.len() {
            let item = self.scene.items[i];
            drawn += u32::from(self.draw_item(&item, list, assets, gpu, textures, view, up, scale));
        }
        // SAFETY: closes ewii_r3d_begin.
        unsafe { r3d::ewii_r3d_end() };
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

    fn set_lights(&mut self, view: Mat4, scale: f32) {
        self.lights.clear();
        for (light, cached) in self.scene.lights.lights.iter().zip(&mut self.slots) {
            let key = shape(light);
            if !matches!(cached, Some((l, s, _)) if *l == key && *s == scale) {
                *cached = Some((key, scale, GxLight::new(light, scale)));
            }
            let Some((_, _, Some(gx))) = *cached else {
                continue;
            };
            let (position, direction) = match light.kind {
                Kind::Directional { to_light } => {
                    (view.transform_vector3(to_light) * SUN_DISTANCE, Vec3::ZERO)
                }
                Kind::Local { position, cone, .. } => (
                    view.transform_point3(position),
                    cone.map_or(Vec3::ZERO, |c| view.transform_vector3(c.axis)),
                ),
            };
            self.lights.push(r3d::Light {
                position: position.to_array(),
                direction: direction.to_array(),
                angle: gx.angle,
                distance: gx.distance,
                color: gx.color,
            });
        }
    }

    fn hemisphere<G: Gpu<Texture = *mut Texture>>(
        &mut self,
        gpu: &mut G,
        hemisphere: HemisphereLight,
        scale: f32,
    ) -> Option<*mut Texture> {
        let texels = lighting::hemisphere_texels(hemisphere, scale);
        let layout = crate::texture::layout(16, 1);
        let tex = match self.hemisphere {
            Some((tex, old)) if old == texels => return Some(tex),
            Some((tex, _)) => tex,
            None => gpu.create(layout, Format::Rgba8, true)?,
        };
        gpu.write_image(
            tex,
            layout,
            &TextureData {
                width: 16,
                height: 1,
                pixels: texels.as_flattened().to_vec(),
                ..Default::default()
            },
        );
        self.hemisphere = Some((tex, texels));
        Some(tex)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_item<G: Gpu<Texture = *mut Texture>>(
        &mut self,
        item: &Item,
        list: &RenderList,
        assets: &AssetStore,
        gpu: &mut G,
        textures: &mut TextureCache<*mut Texture>,
        view: Mat4,
        up: Vec3,
        scale: f32,
    ) -> bool {
        let Some((mesh, bind_pose)) = self.meshes.get(&mut self.memory, assets, item.mesh) else {
            return false;
        };
        let Some(display_list) = mesh.list else {
            return false;
        };
        let model_view = view * item.world;
        let normal = Mat3::from_mat4(model_view);
        if normal.determinant().abs() < 1e-12 {
            return false;
        }
        let normal = normal.inverse().transpose();
        let normal = normal * normal.determinant().abs().cbrt().recip();
        let vertices = match mesh.vertices {
            Some(vertices) => vertices.ptr.cast_const(),
            None => match self.transient.skin(item, bind_pose, list, assets) {
                Some(vertices) => vertices,
                None => return false,
            },
        };
        let s = &item.surface;
        let texture = s.texture.and_then(|id| {
            Some((
                textures.get(gpu, assets, &[], Source::Texture(id.0))?,
                assets.textures.get(id)?.sampler,
            ))
        });
        let (texture, uv, wrap) = match texture {
            Some(((tex, layout), sampler)) => {
                let (u, v) = layout.uv(1.0, 1.0);
                let mode = |wrap: Wrap, image: u32, side: u32| match wrap {
                    _ if image != side => r3d::WRAP_CLAMP,
                    Wrap::Repeat => r3d::WRAP_REPEAT,
                    Wrap::MirrorRepeat => r3d::WRAP_MIRROR,
                    Wrap::ClampToEdge => r3d::WRAP_CLAMP,
                };
                let wrap = [
                    mode(sampler.wrap_u, layout.image_width, layout.width),
                    mode(sampler.wrap_v, layout.image_height, layout.height),
                ];
                (tex, [[u, 0.0, 0.0, 0.0], [0.0, v, 0.0, 0.0]], wrap)
            }
            None => (std::ptr::null_mut(), [[0.0; 4]; 2], [r3d::WRAP_CLAMP; 2]),
        };
        let encode = |c: Vec3| c.to_array().map(srgb_encode);
        let rgb = s.color.truncate();
        let metallic = s.metallic.clamp(0.0, 1.0);
        let diffuse = rgb * (1.0 - metallic);
        let reflected = Vec3::splat(0.04).lerp(rgb, metallic) * s.roughness.clamp(0.0, 1.0).powi(2);
        let (albedo, ambient) = if s.lit {
            (diffuse + reflected, diffuse)
        } else if s.tone_mapped {
            (light::tone_map(rgb, &list.settings), Vec3::ZERO)
        } else {
            (rgb, Vec3::ZERO)
        };
        let draw = r3d::Draw {
            model_view: [0, 1, 2].map(|i| model_view.row(i).to_array()),
            normal: [0, 1, 2].map(|i| normal.row(i).extend(0.0).to_array()),
            uv,
            hemisphere: [
                (normal.transpose() * up).extend(0.5).to_array(),
                [0.0, 0.0, 0.0, 0.5],
            ],
            color: lighting::rgba(encode(albedo), s.color.w),
            ambient: lighting::rgba(encode(ambient), 1.0),
            emissive: lighting::rgba(encode(s.emissive * scale), 1.0),
            vertices: vertices.cast(),
            list: display_list.ptr,
            list_size: display_list.len as u32,
            texture,
            blend: match s.blend {
                Blend::Opaque => r3d::BLEND_OPAQUE,
                Blend::Alpha => r3d::BLEND_ALPHA,
                Blend::Premultiplied => r3d::BLEND_PREMULTIPLIED,
                Blend::Additive => r3d::BLEND_ADDITIVE,
                Blend::Multiply => r3d::BLEND_MULTIPLY,
            },
            cull: match s.cull {
                Cull::Back => r3d::CULL_FRONT,
                Cull::Front => r3d::CULL_BACK,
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
        // SAFETY: the vertices, display list and textures stay alive until GX has finished the frame.
        unsafe { r3d::ewii_r3d_draw(&draw) };
        true
    }
}
