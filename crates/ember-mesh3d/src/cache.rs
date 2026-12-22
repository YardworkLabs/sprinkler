use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashMap;

use ember_gfx::{AssetStore, MeshData, MeshId, Vec3, Vec4};

pub const EVICT_EVERY_FRAMES: u64 = 60;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [u8; 4],
}

pub fn normals(mesh: &MeshData) -> Cow<'_, [Vec3]> {
    if mesh.normals.len() == mesh.positions.len() {
        return Cow::Borrowed(&mesh.normals);
    }
    let count = mesh.positions.len();
    if !mesh.is_indexed() {
        let mut normals = vec![Vec3::Y; count];
        for (&[a, b, c], face) in mesh
            .positions
            .as_chunks::<3>()
            .0
            .iter()
            .zip(normals.as_chunks_mut::<3>().0)
        {
            *face = [(b - a).cross(c - a).normalize_or(Vec3::Y); 3];
        }
        return Cow::Owned(normals);
    }
    let mut normals = vec![Vec3::ZERO; count];
    let triangle = |t: &[u32; 3]| -> Option<[usize; 3]> {
        let [a, b, c] = t.map(|i| i as usize);
        (a.max(b).max(c) < count).then_some([a, b, c])
    };
    for [a, b, c] in mesh.indices.as_chunks::<3>().0.iter().filter_map(triangle) {
        let p = &mesh.positions;
        let n = (p[b] - p[a]).cross(p[c] - p[a]);
        for i in [a, b, c] {
            normals[i] += n;
        }
    }
    Cow::Owned(
        normals
            .into_iter()
            .map(|n| n.normalize_or(Vec3::Y))
            .collect(),
    )
}

pub fn vertices(mesh: &MeshData, color: impl Fn(Vec4) -> [u8; 4], out: &mut Vec<Vertex>) {
    #[inline(always)]
    fn vertex<F: Fn(Vec4) -> [u8; 4]>(
        mesh: &MeshData,
        colors: &Colors<F>,
        i: usize,
        normal: Vec3,
    ) -> Vertex {
        Vertex {
            position: mesh.positions.as_slice()[i].to_array(),
            uv: match mesh.uv0.get(i) {
                Some(uv) => uv.to_array(),
                None => [0.0; 2],
            },
            color: match mesh.colors.get(i) {
                Some(&c) => colors.get(c),
                None => [255; 4],
            },
            normal: normal.to_array(),
        }
    }
    let colors = Colors::for_mesh(mesh, color);
    out.clear();
    out.reserve(mesh.positions.len());
    for (i, &normal) in normals(mesh).iter().enumerate() {
        out.push(vertex(mesh, &colors, i, normal));
    }
}

const COLOR_SLOTS: usize = 256;

type Seen = Option<([u32; 4], [u8; 4])>;

pub struct Colors<F> {
    color: F,
    seen: Box<[Cell<Seen>]>,
}

impl<F: Fn(Vec4) -> [u8; 4]> Colors<F> {
    pub fn for_mesh(mesh: &MeshData, color: F) -> Self {
        let slots = if mesh.colors.is_empty() {
            0
        } else {
            COLOR_SLOTS
        };
        Self {
            color,
            seen: vec![Cell::new(None); slots].into_boxed_slice(),
        }
    }

    #[inline(always)]
    pub fn get(&self, c: Vec4) -> [u8; 4] {
        let key = [c.x.to_bits(), c.y.to_bits(), c.z.to_bits(), c.w.to_bits()];
        let mixed =
            key[0] ^ key[1].rotate_left(7) ^ key[2].rotate_left(14) ^ key[3].rotate_left(21);
        let Some(slot) = self
            .seen
            .get((mixed.wrapping_mul(0x9e37_79b1) >> 24) as usize)
        else {
            return (self.color)(c);
        };
        match slot.get() {
            Some((seen, encoded))
                if seen[0] == key[0]
                    && seen[1] == key[1]
                    && seen[2] == key[2]
                    && seen[3] == key[3] =>
            {
                encoded
            }
            _ => {
                let encoded = (self.color)(c);
                slot.set(Some((key, encoded)));
                encoded
            }
        }
    }
}

pub fn indices<I: TryFrom<u32>>(mesh: &MeshData) -> Result<Option<Vec<I>>, &'static str> {
    if !mesh.is_indexed() {
        return Ok(None);
    }
    let count = mesh.positions.len();
    let whole = &mesh.indices[..mesh.indices.len() / 3 * 3];
    whole
        .iter()
        .map(|&i| {
            if i as usize >= count {
                Err("an index past its vertices")
            } else {
                I::try_from(i).map_err(|_| "an index wider than the GPU's")
            }
        })
        .collect::<Result<Vec<I>, _>>()
        .map(Some)
}

pub trait Gpu {
    type Mesh: Copy;
    type Index: TryFrom<u32>;
    fn color(linear: Vec4) -> [u8; 4];
    fn create(
        &mut self,
        vertices: &[Vertex],
        indices: Option<&[Self::Index]>,
        skinned: bool,
    ) -> Option<Self::Mesh>;
    fn free(&mut self, mesh: Self::Mesh);
}

struct Cached<M> {
    mesh: Option<M>,
    revision: u64,
    bind_pose: Vec<Vertex>,
    retry: Option<u64>,
}

pub struct MeshCache<M> {
    meshes: HashMap<u64, Cached<M>>,
    frames: u64,
    scratch: Vec<Vertex>,
}

impl<M> Default for MeshCache<M> {
    fn default() -> Self {
        Self {
            meshes: HashMap::new(),
            frames: 0,
            scratch: Vec::new(),
        }
    }
}

impl<M: Copy> MeshCache<M> {
    pub fn begin_frame<G: Gpu<Mesh = M>>(&mut self, gpu: &mut G, assets: &AssetStore) {
        if self.frames.is_multiple_of(EVICT_EVERY_FRAMES) {
            self.evict(gpu, assets);
        }
    }

    pub fn end_frame(&mut self) {
        self.frames += 1;
    }

    pub fn get<G: Gpu<Mesh = M>>(
        &mut self,
        gpu: &mut G,
        assets: &AssetStore,
        id: MeshId,
    ) -> Option<(M, &[Vertex])> {
        let revision = assets.meshes.revision(id);
        let current = self.meshes.get(&id.0).is_some_and(|c| {
            c.revision == revision && c.retry.is_none_or(|frame| frame > self.frames)
        });
        if !current {
            self.upload(gpu, assets, id, revision)?;
        }
        let cached = &self.meshes[&id.0];
        Some((cached.mesh?, &cached.bind_pose))
    }

    fn upload<G: Gpu<Mesh = M>>(
        &mut self,
        gpu: &mut G,
        assets: &AssetStore,
        id: MeshId,
        revision: u64,
    ) -> Option<()> {
        let data = assets.meshes.get(id)?;
        let old = self.meshes.remove(&id.0);
        let failed_before = old.as_ref().is_some_and(|old| old.mesh.is_none());
        if let Some(mesh) = old.and_then(|old| old.mesh) {
            gpu.free(mesh);
        }
        let (mut mesh, mut retry, mut bind_pose) = (None, None, Vec::new());
        match indices::<G::Index>(data) {
            Ok(indices) => {
                vertices(data, G::color, &mut self.scratch);
                let skinned = data.is_skinned();
                mesh = gpu.create(&self.scratch, indices.as_deref(), skinned);
                if mesh.is_none() {
                    self.evict(gpu, assets);
                    mesh = gpu.create(&self.scratch, indices.as_deref(), skinned);
                }
                if mesh.is_none() {
                    retry = Some(self.frames + 1);
                    if !failed_before {
                        log::warn!(
                            "mesh {} ({} vertices): out of GPU memory, not drawn until it fits",
                            data.name,
                            data.positions.len()
                        );
                    }
                } else if skinned {
                    bind_pose = std::mem::take(&mut self.scratch);
                }
            }
            Err(why) => {
                if !failed_before {
                    log::warn!("mesh {}: {why}, not drawn", data.name);
                }
            }
        }
        self.meshes.insert(
            id.0,
            Cached {
                mesh,
                revision,
                bind_pose,
                retry,
            },
        );
        Some(())
    }

    fn evict<G: Gpu<Mesh = M>>(&mut self, gpu: &mut G, assets: &AssetStore) {
        self.meshes.retain(|&id, cached| {
            let alive = assets.meshes.contains(MeshId(id));
            if !alive && let Some(mesh) = cached.mesh {
                gpu.free(mesh);
            }
            alive
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, Once};

    use ember_gfx::Vec2;

    use super::*;

    #[derive(Default)]
    struct Fake {
        live: Vec<u32>,
        next: u32,
        room: usize,
        tries: usize,
        last: (Vec<Vertex>, Option<Vec<u16>>, bool),
    }

    impl Gpu for Fake {
        type Mesh = u32;
        type Index = u16;

        fn color(c: Vec4) -> [u8; 4] {
            c.to_array().map(|c| (c * 255.0) as u8)
        }

        fn create(
            &mut self,
            vertices: &[Vertex],
            indices: Option<&[u16]>,
            skinned: bool,
        ) -> Option<u32> {
            self.tries += 1;
            if self.live.len() >= self.room {
                return None;
            }
            self.next += 1;
            self.live.push(self.next);
            self.last = (vertices.to_vec(), indices.map(<[u16]>::to_vec), skinned);
            Some(self.next)
        }

        fn free(&mut self, mesh: u32) {
            self.live.retain(|&m| m != mesh);
        }
    }

    static WARNINGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

    struct Warnings;

    impl log::Log for Warnings {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, record: &log::Record) {
            WARNINGS.lock().unwrap().push(record.args().to_string());
        }
        fn flush(&self) {}
    }

    fn watch_warnings() {
        static INSTALL: Once = Once::new();
        INSTALL.call_once(|| {
            log::set_logger(&Warnings).unwrap();
            log::set_max_level(log::LevelFilter::Warn);
        });
    }

    fn warnings(mesh: &str) -> usize {
        let (failed, full) = (format!("mesh {mesh}:"), format!("mesh {mesh} ("));
        WARNINGS
            .lock()
            .unwrap()
            .iter()
            .filter(|w| w.starts_with(&failed) || w.starts_with(&full))
            .count()
    }

    fn triangle() -> MeshData {
        MeshData {
            positions: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            uv0: vec![Vec2::ZERO, Vec2::X, Vec2::Y],
            colors: vec![Vec4::new(1.0, 0.5, 0.0, 0.5); 3],
            indices: vec![0, 1, 2, 2],
            indexed: true,
            ..Default::default()
        }
    }

    fn named(name: &str, mesh: MeshData) -> MeshData {
        MeshData {
            name: name.into(),
            ..mesh
        }
    }

    #[test]
    fn meshes_upload_once_per_revision_and_go_with_their_asset() {
        let mut assets = AssetStore::new();
        let id = assets.meshes.insert(triangle());
        let mut gpu = Fake {
            room: 8,
            ..Default::default()
        };
        let mut cache = MeshCache::default();
        cache.begin_frame(&mut gpu, &assets);
        assert_eq!(cache.get(&mut gpu, &assets, id).map(|m| m.0), Some(1));
        assert_eq!(cache.get(&mut gpu, &assets, id).map(|m| m.0), Some(1));
        let (vertices, indices, skinned) = &gpu.last;
        assert_eq!(
            (indices.as_deref(), *skinned),
            (Some(&[0, 1, 2][..]), false),
            "the partial triangle is dropped"
        );
        assert_eq!(vertices[1].uv, [1.0, 0.0]);
        assert_eq!(
            vertices[1].normal,
            [0.0, 0.0, 1.0],
            "made from the triangle"
        );
        assert_eq!(
            vertices[0].color,
            [255, 127, 0, 127],
            "the backend's encoding"
        );
        assets.meshes.get_mut(id).unwrap().positions[2] = Vec3::NEG_Y;
        assert_eq!(cache.get(&mut gpu, &assets, id).map(|m| m.0), Some(2));
        assert_eq!(gpu.live, [2]);
        assets.meshes.remove(id);
        cache.end_frame();
        for _ in 1..EVICT_EVERY_FRAMES {
            cache.begin_frame(&mut gpu, &assets);
            cache.end_frame();
        }
        assert_eq!(gpu.live, [2]);
        cache.begin_frame(&mut gpu, &assets);
        assert!(gpu.live.is_empty());
    }

    #[test]
    fn meshes_in_vertex_order_have_no_index_limit() {
        let mut assets = AssetStore::new();
        let id = assets.meshes.insert(MeshData {
            positions: vec![Vec3::ZERO; (1 << 16) + 2],
            ..Default::default()
        });
        let mut gpu = Fake {
            room: 1,
            ..Default::default()
        };
        let mut cache = MeshCache::default();
        assert_eq!(cache.get(&mut gpu, &assets, id).map(|m| m.0), Some(1));
        assert_eq!(
            (gpu.last.0.len(), gpu.last.1.is_none()),
            ((1 << 16) + 2, true)
        );
    }

    #[test]
    fn vertices_in_order_share_face_normals_and_repeated_color_encodings() {
        let mesh = MeshData {
            positions: vec![
                Vec3::ZERO,
                Vec3::X,
                Vec3::Y,
                Vec3::ZERO,
                Vec3::Z,
                Vec3::Y,
                Vec3::X,
            ],
            colors: vec![Vec4::X; 6],
            ..Default::default()
        };
        let calls = Cell::new(0);
        let mut out = Vec::new();
        vertices(
            &mesh,
            |color| {
                calls.set(calls.get() + 1);
                Fake::color(color)
            },
            &mut out,
        );
        assert_eq!(calls.get(), 1);
        assert!(out[..6].iter().all(|v| v.color == Fake::color(Vec4::X)));
        assert_eq!(out[6].color, [255; 4]);
        let normals: Vec<_> = out.iter().map(|v| Vec3::from(v.normal)).collect();
        assert_eq!(
            normals,
            [
                Vec3::Z,
                Vec3::Z,
                Vec3::Z,
                Vec3::NEG_X,
                Vec3::NEG_X,
                Vec3::NEG_X,
                Vec3::Y
            ]
        );
    }

    #[test]
    fn indices_reach_as_far_as_the_gpu_index_type() {
        let mesh = |count: usize, last: u32| MeshData {
            positions: vec![Vec3::ZERO; count],
            indices: vec![0, 1, last],
            ..Default::default()
        };
        assert_eq!(
            indices::<u16>(&mesh(1 << 16, 65535)),
            Ok(Some(vec![0, 1, 65535]))
        );
        assert_eq!(
            indices::<u16>(&mesh((1 << 16) + 1, 65536)),
            Err("an index wider than the GPU's")
        );
        assert_eq!(
            indices::<u32>(&mesh((1 << 16) + 1, 65536)),
            Ok(Some(vec![0, 1, 65536]))
        );
        assert_eq!(
            indices::<u16>(&mesh(3, 3)),
            Err("an index past its vertices")
        );
    }

    #[test]
    fn a_mesh_that_does_not_fit_frees_dead_ones_then_waits_a_frame() {
        watch_warnings();
        let mut assets = AssetStore::new();
        let dead = assets.meshes.insert(triangle());
        let mut gpu = Fake {
            room: 1,
            ..Default::default()
        };
        let mut cache = MeshCache::default();
        assert!(cache.get(&mut gpu, &assets, dead).is_some());
        assets.meshes.remove(dead);
        let id = assets.meshes.insert(named("roomy", triangle()));
        assert_eq!(
            cache.get(&mut gpu, &assets, id).map(|m| m.0),
            Some(2),
            "the dead mesh made room"
        );
        assert_eq!(gpu.live, [2]);

        let big = assets.meshes.insert(named("big", triangle()));
        gpu.tries = 0;
        for _ in 0..5 {
            assert!(cache.get(&mut gpu, &assets, big).is_none());
        }
        assert_eq!(
            gpu.tries, 2,
            "tried and tried again after evicting, once in the frame"
        );
        cache.end_frame();
        cache.begin_frame(&mut gpu, &assets);
        assert!(cache.get(&mut gpu, &assets, big).is_none());
        assert_eq!(gpu.tries, 4, "and once more the next frame");
        assert_eq!(warnings("big"), 1, "warned once");
        gpu.room = 2;
        cache.end_frame();
        assert_eq!(cache.get(&mut gpu, &assets, big).map(|m| m.0), Some(3));
    }

    #[test]
    fn a_mesh_that_cannot_be_drawn_waits_for_its_asset_to_change() {
        watch_warnings();
        let mut assets = AssetStore::new();
        let bad = assets.meshes.insert(named(
            "bad",
            MeshData {
                positions: vec![Vec3::ZERO; 3],
                indices: vec![0, 1, 3],
                ..Default::default()
            },
        ));
        let mut gpu = Fake {
            room: 4,
            ..Default::default()
        };
        let mut cache = MeshCache::default();
        for _ in 0..3 {
            assert!(cache.get(&mut gpu, &assets, bad).is_none());
            cache.end_frame();
        }
        assert_eq!((gpu.tries, warnings("bad")), (0, 1));
        assets.meshes.get_mut(bad).unwrap().indices[2] = 2;
        assert_eq!(cache.get(&mut gpu, &assets, bad).map(|m| m.0), Some(1));
    }

    #[test]
    fn skinned_meshes_keep_their_bind_pose_on_the_cpu() {
        let mut assets = AssetStore::new();
        let id = assets.meshes.insert(MeshData {
            joints: vec![[0; 4]; 3],
            weights: vec![Vec4::X; 3],
            ..triangle()
        });
        let mut gpu = Fake {
            room: 1,
            ..Default::default()
        };
        let mut cache = MeshCache::default();
        let (mesh, bind_pose) = cache.get(&mut gpu, &assets, id).unwrap();
        assert_eq!((mesh, bind_pose.len(), bind_pose[1].uv), (1, 3, [1.0, 0.0]));
        assert!(gpu.last.2);
        let plain = assets.meshes.insert(triangle());
        gpu.room = 2;
        assert!(cache.get(&mut gpu, &assets, plain).unwrap().1.is_empty());
    }
}
