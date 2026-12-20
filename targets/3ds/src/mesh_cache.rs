use std::collections::HashMap;

use ember_core::ember_gfx::{AssetStore, MeshData, MeshId, Vec3, Vec4};

use crate::cut::{Corners, Cut, Grid, Part};

pub const EVICT_EVERY_FRAMES: u64 = 60;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
    pub color: [u8; 4],
    pub normal: [i8; 3],
}

pub fn pack_normal(n: Vec3) -> [i8; 3] {
    (n.normalize_or(Vec3::Y) * 127.0)
        .round()
        .to_array()
        .map(|c| c as i8)
}

pub fn unpack_normal(n: [i8; 3]) -> Vec3 {
    Vec3::from(n.map(f32::from)) / 127.0
}

pub fn write_vertices(mesh: &MeshData, color: impl Fn(Vec4) -> [u8; 4], out: &mut [Vertex]) {
    write_vertices_from(mesh, color, summed_normals(mesh).as_deref(), 0, out);
}

pub(crate) fn summed_normals(mesh: &MeshData) -> Option<Vec<Vec3>> {
    if mesh.normals.len() == mesh.positions.len() || !mesh.is_indexed() {
        return None;
    }
    let p = &mesh.positions;
    let mut normals = vec![Vec3::ZERO; p.len()];
    for t in mesh.indices.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|i| i as usize);
        if a.max(b).max(c) < normals.len() {
            let n = (p[b] - p[a]).cross(p[c] - p[a]);
            for i in [a, b, c] {
                normals[i] += n;
            }
        }
    }
    Some(normals)
}

fn write_vertices_from(
    mesh: &MeshData,
    color: impl Fn(Vec4) -> [u8; 4],
    summed: Option<&[Vec3]>,
    start: usize,
    out: &mut [Vertex],
) {
    let p = &mesh.positions;
    let vertex = |i: usize, normal: Vec3| Vertex {
        position: p[i].to_array(),
        uv: mesh.uv0.get(i).map_or([0.0; 2], |uv| uv.to_array()),
        color: mesh.colors.get(i).map_or([255; 4], |&c| color(c)),
        normal: pack_normal(normal),
    };
    let vertices = out.iter_mut().zip(start..);
    if mesh.normals.len() == p.len() {
        vertices.for_each(|(o, i)| *o = vertex(i, mesh.normals[i]));
    } else if let Some(normals) = summed {
        vertices.for_each(|(o, i)| *o = vertex(i, normals[i]));
    } else {
        let face = |first: usize| {
            if first + 2 < p.len() {
                (p[first + 1] - p[first]).cross(p[first + 2] - p[first])
            } else {
                Vec3::ZERO
            }
        };
        let mut normal = (usize::MAX, Vec3::ZERO);
        for (o, i) in vertices {
            let first = i / 3 * 3;
            if normal.0 != first {
                normal = (first, face(first));
            }
            *o = vertex(i, normal.1);
        }
    }
}

fn whole_triangles(mesh: &MeshData) -> &[u32] {
    &mesh.indices[..mesh.indices.len() / 3 * 3]
}

pub fn index_count<I: TryFrom<u32>>(mesh: &MeshData) -> Result<Option<usize>, &'static str> {
    if !mesh.is_indexed() {
        return Ok(None);
    }
    let count = mesh.positions.len();
    let whole = whole_triangles(mesh);
    for &i in whole {
        if i as usize >= count {
            return Err("an index past its vertices");
        }
        if I::try_from(i).is_err() {
            return Err("an index wider than the GPU's");
        }
    }
    Ok(Some(whole.len()))
}

pub fn write_indices<I: TryFrom<u32>>(mesh: &MeshData, start: usize, out: &mut [I]) {
    for (o, &i) in out.iter_mut().zip(&whole_triangles(mesh)[start..]) {
        *o = I::try_from(i).unwrap_or_else(|_| unreachable!("index_count checked every index"));
    }
}

pub trait Gpu {
    type Mesh: Copy;
    type Index: TryFrom<u32>;
    fn color(linear: Vec4) -> [u8; 4];
    fn create(
        &mut self,
        vertices: usize,
        indices: Option<usize>,
        skinned: bool,
    ) -> Option<Self::Mesh>;
    fn vertices(&mut self, mesh: Self::Mesh, start: usize) -> &mut [Vertex];
    fn indices(&mut self, mesh: Self::Mesh, start: usize) -> &mut [Self::Index];
    fn written(&mut self, mesh: Self::Mesh);
    fn free(&mut self, mesh: Self::Mesh);
}

struct Cached<M> {
    mesh: Option<M>,
    revision: u64,
    bind_pose: Vec<Vertex>,
    retry: Option<u64>,
    grid: Option<Grid>,
    parts: Vec<Part>,
}

pub struct MeshCache<M> {
    meshes: HashMap<u64, Cached<M>>,
    frames: u64,
}

impl<M> Default for MeshCache<M> {
    fn default() -> Self {
        Self {
            meshes: HashMap::new(),
            frames: 0,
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
        grid: Option<Grid>,
    ) -> Option<(M, &[Vertex], &[Part])> {
        let revision = assets.meshes.revision(id);
        let current = self.meshes.get(&id.0).is_some_and(|c| {
            c.revision == revision
                && c.retry.is_none_or(|frame| frame > self.frames)
                && (grid.is_none() || c.grid == grid)
        });
        if !current {
            self.upload(gpu, assets, id, revision, grid)?;
        }
        self.cached(id)
    }

    pub fn cached(&self, id: MeshId) -> Option<(M, &[Vertex], &[Part])> {
        let cached = self.meshes.get(&id.0)?;
        Some((cached.mesh?, &cached.bind_pose, &cached.parts))
    }

    fn upload<G: Gpu<Mesh = M>>(
        &mut self,
        gpu: &mut G,
        assets: &AssetStore,
        id: MeshId,
        revision: u64,
        grid: Option<Grid>,
    ) -> Option<()> {
        let data = assets.meshes.get(id)?;
        let old = self.meshes.remove(&id.0);
        let failed_before = old.as_ref().is_some_and(|old| old.mesh.is_none());
        if let Some(mesh) = old.and_then(|old| old.mesh) {
            gpu.free(mesh);
        }
        let (mut mesh, mut retry, mut bind_pose, mut parts) = (None, None, Vec::new(), Vec::new());
        match index_count::<G::Index>(data) {
            Ok(indices) => {
                let skinned = data.is_skinned();
                if skinned {
                    bind_pose = vec![Vertex::default(); data.positions.len()];
                    write_vertices(data, G::color, &mut bind_pose);
                }
                let corners = Corners {
                    mesh: data,
                    color: G::color,
                    summed: grid.and_then(|_| summed_normals(data)),
                };
                let cut = grid.filter(|_| !skinned).map(|grid| {
                    Cut::new(&corners, &grid, indices.unwrap_or(data.positions.len()) / 3)
                });
                let upload = |gpu: &mut G| match &cut {
                    Some(cut) if !cut.whole() => create_cut(gpu, &corners, cut),
                    _ => create(gpu, data, indices, skinned),
                };
                mesh = upload(gpu);
                if mesh.is_none() {
                    self.evict(gpu, assets);
                    mesh = upload(gpu);
                }
                if let Some(cut) = cut {
                    parts = cut.parts;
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
                grid,
                parts,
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

fn create_cut<G: Gpu, C: Fn(Vec4) -> [u8; 4]>(
    gpu: &mut G,
    corners: &Corners<'_, C>,
    cut: &Cut,
) -> Option<G::Mesh> {
    let mesh = gpu.create(cut.vertices(), None, false)?;
    let mut start = 0;
    while start < cut.vertices() {
        let room = gpu.vertices(mesh, start);
        cut.write(corners, start, room);
        start += room.len();
        gpu.written(mesh);
    }
    Some(mesh)
}

fn create<G: Gpu>(
    gpu: &mut G,
    data: &MeshData,
    indices: Option<usize>,
    skinned: bool,
) -> Option<G::Mesh> {
    let mesh = gpu.create(data.positions.len(), indices, skinned)?;
    let vertices = if skinned { 0 } else { data.positions.len() };
    let summed = if vertices > 0 {
        summed_normals(data)
    } else {
        None
    };
    let mut start = 0;
    while start < vertices {
        let room = gpu.vertices(mesh, start);
        write_vertices_from(data, G::color, summed.as_deref(), start, room);
        start += room.len();
        gpu.written(mesh);
    }
    let mut start = 0;
    while start < indices.unwrap_or(0) {
        let room = gpu.indices(mesh, start);
        write_indices(data, start, room);
        start += room.len();
        gpu.written(mesh);
    }
    Some(mesh)
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, Once};

    use ember_core::ember_gfx::Vec2;

    use super::*;

    #[derive(Default)]
    struct Fake {
        live: Vec<u32>,
        next: u32,
        room: usize,
        tries: usize,
        part: usize,
        staging: (Vec<Vertex>, Vec<u16>),
        pending: Option<(bool, usize)>,
        parts: usize,
        last: (Vec<Vertex>, Option<Vec<u16>>, bool),
    }

    impl Fake {
        fn part_len(&self, left: usize) -> usize {
            if self.part == 0 {
                left
            } else {
                left.min(self.part)
            }
        }
    }

    impl Gpu for Fake {
        type Mesh = u32;
        type Index = u16;

        fn color(c: Vec4) -> [u8; 4] {
            c.to_array().map(|c| (c * 255.0) as u8)
        }

        fn create(
            &mut self,
            vertices: usize,
            indices: Option<usize>,
            skinned: bool,
        ) -> Option<u32> {
            self.tries += 1;
            if self.live.len() >= self.room {
                return None;
            }
            self.next += 1;
            self.live.push(self.next);
            self.last = (
                vec![Vertex::default(); if skinned { 0 } else { vertices }],
                indices.map(|n| vec![u16::MAX; n]),
                skinned,
            );
            Some(self.next)
        }

        fn vertices(&mut self, _: u32, start: usize) -> &mut [Vertex] {
            let len = self.part_len(self.last.0.len() - start);
            self.pending = Some((false, start));
            self.staging.0 = vec![Vertex::default(); len];
            &mut self.staging.0
        }

        fn indices(&mut self, _: u32, start: usize) -> &mut [u16] {
            let len = self.part_len(self.last.1.as_ref().unwrap().len() - start);
            self.pending = Some((true, start));
            self.staging.1 = vec![u16::MAX; len];
            &mut self.staging.1
        }

        fn written(&mut self, _: u32) {
            self.parts += 1;
            match self.pending.take().unwrap() {
                (false, start) => self.last.0[start..start + self.staging.0.len()]
                    .copy_from_slice(&self.staging.0),
                (true, start) => self.last.1.as_mut().unwrap()[start..start + self.staging.1.len()]
                    .copy_from_slice(&self.staging.1),
            }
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
        assert_eq!(cache.get(&mut gpu, &assets, id, None).map(|m| m.0), Some(1));
        assert_eq!(cache.get(&mut gpu, &assets, id, None).map(|m| m.0), Some(1));
        let (vertices, indices, skinned) = &gpu.last;
        assert_eq!(
            (indices.as_deref(), *skinned),
            (Some(&[0, 1, 2][..]), false),
            "the partial triangle is dropped"
        );
        assert_eq!(vertices[1].uv, [1.0, 0.0]);
        assert_eq!(vertices[1].normal, [0, 0, 127], "made from the triangle");
        assert_eq!(
            vertices[0].color,
            [255, 127, 0, 127],
            "the backend's encoding"
        );
        assets.meshes.get_mut(id).unwrap().positions[2] = Vec3::NEG_Y;
        assert_eq!(cache.get(&mut gpu, &assets, id, None).map(|m| m.0), Some(2));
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
    fn meshes_on_a_cut_image_upload_cut_along_its_tiles_once_per_grid() {
        let grid = |side: f32| {
            Some(Grid {
                size: Vec2::splat(256.0),
                tile: Vec2::splat(side),
                columns: (256.0 / side) as u32,
                rows: (256.0 / side) as u32,
            })
        };
        let quad = |x0: f32, x1: f32| {
            let (u0, u1) = (x0 / 256.0, x1 / 256.0);
            MeshData {
                positions: vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::ONE],
                uv0: vec![
                    Vec2::new(u0, 0.0),
                    Vec2::new(u1, 0.0),
                    Vec2::new(u0, 0.1),
                    Vec2::new(u1, 0.1),
                ],
                indices: vec![0, 1, 2, 2, 1, 3],
                indexed: true,
                ..Default::default()
            }
        };
        let mut assets = AssetStore::new();
        let inside = assets.meshes.insert(quad(130.0, 250.0));
        let across = assets.meshes.insert(quad(100.0, 200.0));
        let mut gpu = Fake {
            room: 8,
            ..Default::default()
        };
        let mut cache = MeshCache::default();
        let (_, _, parts) = cache.get(&mut gpu, &assets, inside, grid(128.0)).unwrap();
        assert_eq!(
            parts,
            [Part {
                tile: 1,
                first: 0,
                count: 6
            }]
        );
        assert!(
            gpu.last.1.is_some(),
            "a mesh inside one tile keeps its indices"
        );
        let parts = cache
            .get(&mut gpu, &assets, across, grid(128.0))
            .unwrap()
            .2
            .to_vec();
        assert_eq!(
            parts.iter().map(|p| p.tile).collect::<Vec<_>>(),
            [0, 1, 0, 1]
        );
        assert_eq!(
            parts.last().map(|p| (p.first + p.count) as usize),
            Some(gpu.last.0.len())
        );
        assert!(gpu.last.1.is_none() && gpu.last.0.iter().all(|v| (0.0..=0.1).contains(&v.uv[1])));
        let tries = gpu.tries;
        assert!(cache.get(&mut gpu, &assets, across, grid(128.0)).is_some());
        assert!(
            cache
                .get(&mut gpu, &assets, across, None)
                .is_some_and(|(_, _, parts)| parts.len() == 4),
            "drawn whole from the cut"
        );
        assert_eq!(gpu.tries, tries);
        assert_eq!(
            cache.get(&mut gpu, &assets, across, grid(256.0)).unwrap().2,
            [Part {
                tile: 0,
                first: 0,
                count: 6
            }]
        );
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
        assert_eq!(cache.get(&mut gpu, &assets, id, None).map(|m| m.0), Some(1));
        assert_eq!(
            (gpu.last.0.len(), gpu.last.1.is_none()),
            ((1 << 16) + 2, true)
        );
    }

    #[test]
    fn indices_reach_as_far_as_the_gpu_index_type() {
        let mesh = |count: usize, last: u32| MeshData {
            positions: vec![Vec3::ZERO; count],
            indices: vec![0, 1, last],
            ..Default::default()
        };
        assert_eq!(index_count::<u16>(&mesh(1 << 16, 65535)), Ok(Some(3)));
        let mut out = [0u16; 3];
        write_indices(&mesh(1 << 16, 65535), 0, &mut out);
        assert_eq!(out, [0, 1, 65535]);
        assert_eq!(
            index_count::<u16>(&mesh((1 << 16) + 1, 65536)),
            Err("an index wider than the GPU's")
        );
        assert_eq!(index_count::<u32>(&mesh((1 << 16) + 1, 65536)), Ok(Some(3)));
        assert_eq!(
            index_count::<u16>(&mesh(3, 3)),
            Err("an index past its vertices")
        );
    }

    #[test]
    fn meshes_without_normals_take_their_triangles() {
        let p = |x: f32, y: f32| Vec3::new(x, y, 0.0);
        let mut mesh = MeshData {
            positions: vec![
                p(0.0, 0.0),
                p(1.0, 0.0),
                p(0.0, 1.0),
                p(0.0, 0.0),
                p(0.0, 1.0),
                p(1.0, 0.0),
                p(5.0, 5.0),
            ],
            ..Default::default()
        };
        let mut out = vec![Vertex::default(); mesh.positions.len()];
        write_vertices(&mesh, |_| [0; 4], &mut out);
        let normals: Vec<[i8; 3]> = out.iter().map(|v| v.normal).collect();
        assert_eq!(
            normals,
            [[0, 0, 127]; 3]
                .into_iter()
                .chain([[0, 0, -127]; 3])
                .chain([[0, 127, 0]])
                .collect::<Vec<_>>(),
            "the vertex past the last triangle points up"
        );
        assert_eq!(
            (out[6].position, out[6].uv, out[6].color),
            ([5.0, 5.0, 0.0], [0.0; 2], [255; 4])
        );

        mesh.positions.push(p(1.0, 1.0));
        mesh.indices = vec![0, 1, 2, 1, 7, 2];
        let mut out = vec![Vertex::default(); mesh.positions.len()];
        write_vertices(&mesh, |_| [0; 4], &mut out);
        assert_eq!(
            (out[1].normal, out[7].normal),
            ([0, 0, 127], [0, 0, 127]),
            "shared by both triangles"
        );
        assert_eq!(out[6].normal, [0, 127, 0], "in no triangle");

        mesh.normals = vec![Vec3::new(0.0, -2.0, 2.0); mesh.positions.len()];
        write_vertices(&mesh, |_| [0; 4], &mut out);
        assert!(
            out.iter().all(|v| v.normal == [0, -90, 90]),
            "its own, as a unit vector"
        );
        assert!(
            unpack_normal(out[0].normal).abs_diff_eq(Vec3::new(0.0, -1.0, 1.0).normalize(), 0.01)
        );
    }

    #[test]
    fn meshes_written_in_parts_match_those_written_whole() {
        let p = |i: u32| Vec3::new(i as f32, (i * i % 7) as f32, (i % 3) as f32);
        let unindexed = MeshData {
            positions: (0..11).map(p).collect(),
            ..Default::default()
        };
        let indexed = MeshData {
            positions: (0..9).map(p).collect(),
            indices: vec![0, 1, 2, 2, 1, 3, 4, 5, 6, 6, 7, 8, 8, 3, 0],
            ..Default::default()
        };
        let skinned = MeshData {
            joints: vec![[0; 4]; 9],
            weights: vec![Vec4::X; 9],
            ..indexed.clone()
        };
        for mesh in [unindexed, indexed, skinned] {
            let written = |part: usize| {
                let mut assets = AssetStore::new();
                let id = assets.meshes.insert(mesh.clone());
                let mut gpu = Fake {
                    room: 1,
                    part,
                    ..Default::default()
                };
                assert!(
                    MeshCache::default()
                        .get(&mut gpu, &assets, id, None)
                        .is_some()
                );
                (gpu.last, gpu.parts)
            };
            let (whole, parts) = written(0);
            assert_eq!(
                parts,
                usize::from(!whole.2) + usize::from(whole.1.is_some())
            );
            let (split, parts) = written(4);
            assert_eq!(split, whole);
            assert_eq!(
                parts,
                whole.0.len().div_ceil(4) + whole.1.as_ref().map_or(0, |i| i.len().div_ceil(4))
            );
            if !whole.2 {
                let mut out = vec![Vertex::default(); mesh.positions.len()];
                write_vertices(&mesh, Fake::color, &mut out);
                assert_eq!(whole.0, out, "as the CPU copy");
            }
        }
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
        assert!(cache.get(&mut gpu, &assets, dead, None).is_some());
        assets.meshes.remove(dead);
        let id = assets.meshes.insert(named("roomy", triangle()));
        assert_eq!(
            cache.get(&mut gpu, &assets, id, None).map(|m| m.0),
            Some(2),
            "the dead mesh made room"
        );
        assert_eq!(gpu.live, [2]);

        let big = assets.meshes.insert(named("big", triangle()));
        gpu.tries = 0;
        for _ in 0..5 {
            assert!(cache.get(&mut gpu, &assets, big, None).is_none());
        }
        assert_eq!(
            gpu.tries, 2,
            "tried and tried again after evicting, once in the frame"
        );
        cache.end_frame();
        cache.begin_frame(&mut gpu, &assets);
        assert!(cache.get(&mut gpu, &assets, big, None).is_none());
        assert_eq!(gpu.tries, 4, "and once more the next frame");
        assert_eq!(warnings("big"), 1, "warned once");
        gpu.room = 2;
        cache.end_frame();
        assert_eq!(
            cache.get(&mut gpu, &assets, big, None).map(|m| m.0),
            Some(3)
        );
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
            assert!(cache.get(&mut gpu, &assets, bad, None).is_none());
            cache.end_frame();
        }
        assert_eq!((gpu.tries, warnings("bad")), (0, 1));
        assets.meshes.get_mut(bad).unwrap().indices[2] = 2;
        assert_eq!(
            cache.get(&mut gpu, &assets, bad, None).map(|m| m.0),
            Some(1)
        );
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
        let (mesh, bind_pose, _) = cache.get(&mut gpu, &assets, id, None).unwrap();
        assert_eq!((mesh, bind_pose.len(), bind_pose[1].uv), (1, 3, [1.0, 0.0]));
        assert_eq!(
            (gpu.last.0.len(), gpu.last.1.as_deref(), gpu.last.2),
            (0, Some(&[0, 1, 2][..]), true),
            "only the indices go to the GPU"
        );
        let plain = assets.meshes.insert(triangle());
        gpu.room = 2;
        assert!(
            cache
                .get(&mut gpu, &assets, plain, None)
                .unwrap()
                .1
                .is_empty()
        );
    }
}
