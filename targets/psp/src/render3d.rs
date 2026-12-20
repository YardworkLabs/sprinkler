use std::collections::HashMap;
use std::ptr;

use ember_core::ember_gfx::{
    Aabb, AssetStore, Frame3d, Mat3, Mat4, MeshId, Range, RenderList, Vec3, Vec4, Wrap,
};
use ember_core::{Color, Engine};
use ember_mesh3d::cache::{self, MeshCache, Vertex};
use ember_mesh3d::light::{self, Cone, Kind, Light};
use ember_mesh3d::scene::{self, Blend, Cull, Item, Scene, Surface};
use ember_mesh3d::skin;
use ember_quad2d::cache::{Gpu, TextureCache};
use ember_quad2d::draw::{Source, rgba32};

use crate::clip::{self, Clipper};
use crate::lighting::{self, Fit, SLOTS, SlotColor};
use crate::sys::r3d::{self, Draw, Light as GeLight, Scene as SceneParams};
use crate::sys::{EpTexture, MeshVertex};

const ASPECT: f32 = crate::WINDOW_WIDTH as f32 / crate::WINDOW_HEIGHT as f32;
const GE_DEPTH: Mat4 = Mat4::from_cols(
    Vec4::X,
    Vec4::Y,
    Vec4::new(0.0, 0.0, 2.0, 0.0),
    Vec4::new(0.0, 0.0, -1.0, 1.0),
);
const FAR_DEPTH: f32 = 1.0 - 1.0 / 32767.5;

#[derive(Clone, Copy)]
struct Buffers {
    vertices: *mut MeshVertex,
    vertex_count: usize,
    indices: *mut u16,
    count: u32,
}

struct Main;

impl cache::Gpu for Main {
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

    fn create(
        &mut self,
        vertices: &[Vertex],
        indices: Option<&[u16]>,
        skinned: bool,
    ) -> Option<Buffers> {
        let (v, vertex_count) = if skinned {
            (ptr::null_mut(), 0)
        } else {
            (upload(vertices.iter().map(ge_vertex))?, vertices.len())
        };
        let (indices, count) = match indices {
            Some(indices) => match upload(indices.iter().copied()) {
                Some(i) => (i, indices.len()),
                None => {
                    // SAFETY: allocated just above, never handed to the GE.
                    unsafe { free(v, vertex_count) };
                    return None;
                }
            },
            None => (ptr::null_mut(), vertices.len() / 3 * 3),
        };
        let Ok(count) = u32::try_from(count) else {
            // SAFETY: allocated just above, never handed to the GE.
            unsafe {
                free(v, vertex_count);
                free(indices, count);
            }
            return None;
        };
        Some(Buffers {
            vertices: v,
            vertex_count,
            indices,
            count,
        })
    }

    fn free(&mut self, mesh: Buffers) {
        // SAFETY: allocated by `upload`, dropped by the cache, and the GE has finished reading them
        // (MeshCache frees only before the frame's first draw of a mesh, and ep_frame_end waits for
        // the GE).
        unsafe {
            free(mesh.vertices, mesh.vertex_count);
            free(mesh.indices, mesh.count as usize);
        }
    }
}

fn ge_vertex(v: &Vertex) -> MeshVertex {
    MeshVertex {
        uv: v.uv,
        color: u32::from_le_bytes(v.color),
        normal: v.normal,
        position: v.position,
    }
}

fn writeback<T>(data: &[T]) {
    let Ok(bytes) = u32::try_from(size_of_val(data)) else {
        return;
    };
    if bytes == 0 {
        return;
    }
    // SAFETY: only reads the range.
    unsafe { r3d::ep_writeback(data.as_ptr().cast(), bytes) };
}

fn upload<T>(data: impl ExactSizeIterator<Item = T>) -> Option<*mut T> {
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(data.len()).ok()?;
    buffer.extend(data);
    let buffer = buffer.into_boxed_slice();
    writeback(&buffer);
    Some(Box::into_raw(buffer).cast::<T>())
}

unsafe fn free<T>(p: *mut T, len: usize) {
    if !p.is_null() {
        // SAFETY: the caller's: `upload` boxed exactly `len` values.
        drop(unsafe { Box::from_raw(ptr::slice_from_raw_parts_mut(p, len)) });
    }
}

type SkinKey = (u64, Option<(u32, u32)>);

#[derive(Default)]
struct Skinned {
    buffers: Vec<Box<[MeshVertex]>>,
    used: usize,
    done: HashMap<SkinKey, (usize, Aabb)>,
    scratch: Vec<Vertex>,
}

impl Skinned {
    fn begin_frame(&mut self) {
        self.buffers.truncate(self.used);
        self.used = 0;
        self.done.clear();
    }

    fn skin(
        &mut self,
        id: MeshId,
        bind_pose: &[Vertex],
        skin: Option<Range>,
        list: &RenderList,
        assets: &AssetStore,
    ) -> Option<(&[MeshVertex], Aabb)> {
        let len = bind_pose.len();
        let key = (id.0, skin.map(|r| (r.start, r.count)));
        if let Some(&(i, bounds)) = self.done.get(&key) {
            return Some((&self.buffers[i][..len], bounds));
        }
        let joints = match skin {
            Some(r) => Some((
                assets.meshes.get(id)?,
                list.joint_matrices
                    .get(r.start as usize..(r.start.checked_add(r.count)? as usize))?,
            )),
            None => None,
        };
        self.scratch.clear();
        self.scratch.resize(len, Vertex::default());
        match joints {
            Some((mesh, joints)) => skin::skin(mesh, bind_pose, joints, &mut self.scratch),
            None => self.scratch.copy_from_slice(bind_pose),
        }
        let i = self.take(len)?;
        let out = &mut self.buffers[i][..len];
        for (o, v) in out.iter_mut().zip(&self.scratch) {
            *o = ge_vertex(v);
        }
        writeback(out);
        let bounds = Aabb::from_points(self.scratch.iter().map(|v| Vec3::from(v.position)));
        self.done.insert(key, (i, bounds));
        Some((&self.buffers[i][..len], bounds))
    }

    fn take(&mut self, len: usize) -> Option<usize> {
        match self.buffers[self.used..]
            .iter()
            .position(|b| b.len() >= len)
        {
            Some(i) => self.buffers.swap(self.used, self.used + i),
            None => {
                let mut buffer = Vec::new();
                buffer.try_reserve_exact(len).ok()?;
                buffer.resize(len, MeshVertex::default());
                self.buffers.push(buffer.into_boxed_slice());
                let last = self.buffers.len() - 1;
                self.buffers.swap(self.used, last);
            }
        }
        self.used += 1;
        Some(self.used - 1)
    }
}

type FitCache = Option<(Light, f32, Option<Fit>)>;

pub struct Renderer3d {
    meshes: MeshCache<Buffers>,
    scene: Scene,
    fits: [FitCache; SLOTS],
    lights: Vec<GeLight>,
    slots: Vec<SlotColor>,
    ambient: Vec3,
    specular: [Option<(f32, f32)>; 32],
    skinned: Skinned,
    clipper: Clipper,
    warned_full: bool,
    warned_cut: bool,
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

fn fit_key(light: &Light) -> Light {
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

fn specular(cache: &mut [Option<(f32, f32)>; 32], roughness: f32) -> (f32, f32) {
    let step = (roughness.clamp(0.0, 1.0) * 31.0).round() as usize;
    *cache[step].get_or_insert_with(|| lighting::specular(step as f32 / 31.0))
}

impl Renderer3d {
    pub fn new() -> Self {
        Self {
            meshes: MeshCache::default(),
            scene: Scene::default(),
            fits: [None; SLOTS],
            lights: Vec::with_capacity(SLOTS),
            slots: Vec::with_capacity(SLOTS),
            ambient: Vec3::ZERO,
            specular: [None; 32],
            skinned: Skinned::default(),
            clipper: Clipper::default(),
            warned_full: false,
            warned_cut: false,
            logged: false,
        }
    }

    pub fn draw<G: Gpu<Texture = *mut EpTexture>>(
        &mut self,
        engine: &Engine,
        gpu: &mut G,
        textures: &mut TextureCache<*mut EpTexture>,
    ) {
        self.skinned.begin_frame();
        let assets = &engine.assets;
        self.meshes.begin_frame(&mut Main, assets);
        if let Some(list) = scene_list(engine) {
            self.draw_scene(list, assets, gpu, textures);
        }
        self.meshes.end_frame();
    }

    fn draw_scene<G: Gpu<Texture = *mut EpTexture>>(
        &mut self,
        list: &RenderList,
        assets: &AssetStore,
        gpu: &mut G,
        textures: &mut TextureCache<*mut EpTexture>,
    ) {
        scene::collect(list, assets, ASPECT, SLOTS, &mut self.scene);
        let scale = light::exposure_scale(&list.settings);
        let view = self.scene.camera.view;
        self.set_lights(view, scale);
        let projection = GE_DEPTH * self.scene.camera.projection;
        let w = projection.row(3);
        let far_projection =
            Mat4::from_cols(projection.row(0), projection.row(1), w * FAR_DEPTH, w).transpose();
        let params = SceneParams {
            projection: projection.to_cols_array(),
            far_projection: far_projection.to_cols_array(),
            lights: self.lights.as_ptr(),
            light_count: self.lights.len() as u32,
        };
        // SAFETY: the lights live for the call, which copies them into the list.
        unsafe { r3d::ep_r3d_begin(&params) };
        let mut drawn = 0;
        for i in 0..self.scene.items.len() {
            let item = self.scene.items[i];
            match self.draw_item(&item, list, assets, gpu, textures, view, scale) {
                Some(d) => drawn += u32::from(d),
                None => {
                    if !std::mem::replace(&mut self.warned_full, true) {
                        log::warn!(
                            "render3d: the scene's half of the display list is full, the rest of the 3D scene is not drawn"
                        );
                    }
                    break;
                }
            }
        }
        // SAFETY: closes ep_r3d_begin.
        let bytes = unsafe { r3d::ep_r3d_end() };
        if !std::mem::replace(&mut self.logged, true) {
            let s = &self.scene;
            log::info!(
                "render3d: first scene: {drawn} of {} items drawn, {} culled, {} lines or points left out, {} of {} lights ({} left out), {} KiB of the display list",
                s.items.len(),
                s.culled,
                s.skipped,
                self.lights.len(),
                SLOTS,
                s.lights.dropped,
                bytes / 1024
            );
        }
    }

    fn set_lights(&mut self, view: Mat4, scale: f32) {
        self.lights.clear();
        self.slots.clear();
        for (i, light) in self.scene.lights.lights.iter().enumerate() {
            let key = fit_key(light);
            let cached = &mut self.fits[i];
            if !matches!(cached, Some((l, s, _)) if *l == key && *s == scale) {
                *cached = Some((key, scale, Fit::new(light, scale)));
            }
            let Some((_, _, Some(fit))) = *cached else {
                continue;
            };
            let (kind, position, direction) = match light.kind {
                Kind::Directional { to_light } => (
                    r3d::DIRECTIONAL,
                    view.transform_vector3(to_light).normalize_or(Vec3::Z),
                    Vec3::ZERO,
                ),
                Kind::Local { position, cone, .. } => {
                    let direction = cone.map_or(Vec3::ZERO, |c| -view.transform_vector3(c.axis));
                    (
                        if cone.is_some() {
                            r3d::SPOT
                        } else {
                            r3d::POINT
                        },
                        view.transform_point3(position),
                        direction,
                    )
                }
            };
            let (exponent, cutoff) = fit.spot.unwrap_or_default();
            self.lights.push(GeLight {
                position: position.to_array(),
                direction: direction.to_array(),
                attenuation: fit.attenuation,
                exponent,
                cutoff,
                kind,
                specular: 1,
            });
            self.slots.push(SlotColor {
                color: fit.color,
                specular: true,
                everywhere: kind == r3d::DIRECTIONAL,
            });
        }
        let hemisphere = lighting::hemisphere(self.scene.lights.hemisphere, scale);
        self.ambient = hemisphere.flat;
        if self.lights.len() < SLOTS && hemisphere.light.max_element() > 0.0 {
            let towards = view
                .transform_vector3(if hemisphere.from_sky {
                    Vec3::Y
                } else {
                    Vec3::NEG_Y
                })
                .normalize_or(Vec3::Y);
            self.lights.push(GeLight {
                position: towards.to_array(),
                kind: r3d::DIRECTIONAL,
                ..Default::default()
            });
            self.slots.push(SlotColor {
                color: hemisphere.light,
                specular: false,
                everywhere: true,
            });
            self.ambient = hemisphere.ambient;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_item<G: Gpu<Texture = *mut EpTexture>>(
        &mut self,
        item: &Item,
        list: &RenderList,
        assets: &AssetStore,
        gpu: &mut G,
        textures: &mut TextureCache<*mut EpTexture>,
        view: Mat4,
        scale: f32,
    ) -> Option<bool> {
        let (Some((buffers, bind_pose)), Some(mesh)) = (
            self.meshes.get(&mut Main, assets, item.mesh),
            assets.meshes.get(item.mesh),
        ) else {
            return Some(false);
        };
        let model_view = view * item.world;
        if buffers.count == 0 || Mat3::from_mat4(model_view).determinant().abs() < 1e-12 {
            return Some(false);
        }
        // SAFETY: the cache's live buffers, `count` indices when not null.
        let indices = (!buffers.indices.is_null()).then(|| unsafe {
            std::slice::from_raw_parts(buffers.indices, buffers.count as usize)
        });
        let (vertices, bounds) = if bind_pose.is_empty() {
            // SAFETY: a mesh that is not skinned has its `vertex_count` vertices.
            (
                unsafe { std::slice::from_raw_parts(buffers.vertices, buffers.vertex_count) },
                mesh.bounds,
            )
        } else {
            match self
                .skinned
                .skin(item.mesh, bind_pose, item.skin, list, assets)
            {
                Some(skinned) => skinned,
                None => return Some(false),
            }
        };
        let s = &match item.surface {
            s if !s.lit && s.tone_mapped => Surface {
                color: light::tone_map(s.color.truncate(), &list.settings).extend(s.color.w),
                ..s
            },
            s => s,
        };
        let texture = s.texture.and_then(|id| {
            Some((
                textures.get(gpu, assets, &[], Source::Texture(id.0))?,
                assets.textures.get(id)?.sampler,
            ))
        });
        let (texture, uv_scale, repeat) = match texture {
            Some(((tex, layout), sampler)) => {
                let (u, v) = layout.uv(1.0, 1.0);
                let repeats =
                    |wrap: Wrap, image: u32, side: u32| image == side && wrap != Wrap::ClampToEdge;
                let repeat = (u8::from(repeats(sampler.wrap_u, layout.image_width, layout.width))
                    * r3d::REPEAT_U)
                    | (u8::from(repeats(sampler.wrap_v, layout.image_height, layout.height))
                        * r3d::REPEAT_V);
                (tex.cast_const(), [u, v], repeat)
            }
            None => (ptr::null(), [1.0, 1.0], 0),
        };
        let colors = lighting::colors(
            s,
            &self.slots,
            self.ambient,
            scale,
            specular(&mut self.specular, s.roughness),
        );
        let clip = self.scene.camera.projection * model_view;
        let halve = s.lit && colors.lights != 0;
        let (vertices, indices, count, copied) = if clip::needs_cpu(
            &clip,
            &bounds,
            buffers.count as usize / 3,
            halve,
        ) {
            // SAFETY: between ep_r3d_begin and ep_r3d_end.
            let room = unsafe { r3d::ep_r3d_room() } as usize;
            if room == 0 {
                return None;
            }
            match self
                .clipper
                .triangles(vertices, indices, clip, s.cull, halve, room)
            {
                Some(cut) if cut.indices.is_empty() => return Some(false),
                Some(cut) => (
                    cut.vertices.as_ptr(),
                    cut.indices.as_ptr(),
                    cut.indices.len() as u32,
                    cut.vertices.len() as u32,
                ),
                None => {
                    if !std::mem::replace(&mut self.warned_cut, true) {
                        log::warn!(
                            "render3d: mesh {} cuts into more triangles than the {} KiB left of the scene's display list, not drawn",
                            mesh.name,
                            room / 1024
                        );
                    }
                    return Some(false);
                }
            }
        } else {
            (
                vertices.as_ptr(),
                indices.map_or(ptr::null(), <[u16]>::as_ptr),
                buffers.count,
                0,
            )
        };
        let draw = Draw {
            model_view: model_view.to_cols_array(),
            vertices,
            indices,
            count,
            copied,
            texture,
            uv_scale,
            ambient: colors.ambient,
            emissive: colors.emissive,
            diffuse: colors.diffuse,
            specular: colors.specular,
            shininess: colors.shininess,
            lights: colors.lights,
            blend: match s.blend {
                Blend::Opaque => r3d::BLEND_OPAQUE,
                Blend::Alpha => r3d::BLEND_ALPHA,
                Blend::Premultiplied => r3d::BLEND_PREMULTIPLIED,
                Blend::Additive => r3d::BLEND_ADDITIVE,
                Blend::Multiply => r3d::BLEND_MULTIPLY,
            },
            cull: match s.cull {
                Cull::Back => r3d::CULL_BACK,
                Cull::Front => r3d::CULL_FRONT,
                Cull::None => r3d::CULL_NONE,
            },
            depth: (u8::from(s.depth_test) * r3d::DEPTH_TEST)
                | (u8::from(s.depth_write) * r3d::DEPTH_WRITE),
            alpha_ref: s
                .cutoff
                .map_or(0, |c| (c * 255.0).round().clamp(1.0, 255.0) as u8),
            repeat,
            vertex_colors: u8::from(s.vertex_colors),
            far: u8::from(s.far),
            two_sided: u8::from(s.double_sided && s.lit && s.cull != Cull::Back),
            powered: u8::from(colors.powered),
        };
        // SAFETY: the mesh and skinned buffers and the texture stay alive until the GE has finished
        // the frame; cut vertices are copied into the list by the call.
        (unsafe { r3d::ep_r3d_draw(&draw) } != 0).then_some(true)
    }
}
