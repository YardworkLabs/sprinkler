use std::collections::{HashMap, VecDeque};

use ember_core::ember_gfx::mips::srgb_to_linear;
use ember_core::ember_gfx::{AssetStore, MeshData, MeshId, Vec2, Vec3, Vec4};
use ember_mesh3d::cache::Colors;

use crate::cut::{Corners, Cut, Grid, Part};

pub const EVICT_EVERY_FRAMES: u64 = 60;
pub(crate) const SLICE: usize = 256;
const WAITING: usize = 8192;
const LARGE: usize = 4096;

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

pub fn unpack_color([r, g, b, a]: [u8; 4]) -> Vec4 {
    let [r, g, b] = [r, g, b].map(|c| srgb_to_linear(f32::from(c) / 255.0));
    Vec4::new(r, g, b, f32::from(a) / 255.0)
}

pub fn write_vertices(mesh: &MeshData, color: impl Fn(Vec4) -> [u8; 4], out: &mut [Vertex]) {
    write_vertices_from(
        mesh,
        &Colors::for_mesh(mesh, color),
        summed_normals(mesh).as_deref(),
        0,
        out,
    );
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

fn write_vertices_from<F: Fn(Vec4) -> [u8; 4]>(
    mesh: &MeshData,
    colors: &Colors<F>,
    summed: Option<&[Vec3]>,
    start: usize,
    out: &mut [Vertex],
) {
    #[inline(always)]
    fn vertex<F: Fn(Vec4) -> [u8; 4]>(
        mesh: &MeshData,
        colors: &Colors<F>,
        i: usize,
        normal: [i8; 3],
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
            normal,
        }
    }
    let p = mesh.positions.as_slice();
    let vertices = out.iter_mut().zip(start..);
    if mesh.normals.len() == p.len() {
        vertices.for_each(|(o, i)| *o = vertex(mesh, colors, i, pack_normal(mesh.normals[i])));
    } else if let Some(normals) = summed {
        vertices.for_each(|(o, i)| *o = vertex(mesh, colors, i, pack_normal(normals[i])));
    } else {
        let face = |first: usize| {
            if first + 2 < p.len() {
                (p[first + 1] - p[first]).cross(p[first + 2] - p[first])
            } else {
                Vec3::ZERO
            }
        };
        let mut normal = (usize::MAX, [0; 3]);
        for (o, i) in vertices {
            let first = i / 3 * 3;
            if normal.0 != first {
                normal = (first, pack_normal(face(first)));
            }
            *o = vertex(mesh, colors, i, normal.1);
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
    type Index: TryFrom<u32> + Into<u32> + Copy;
    fn color(linear: Vec4) -> [u8; 4];
    fn linear(color: [u8; 4]) -> Vec4;
    fn create(
        &mut self,
        vertices: usize,
        indices: Option<usize>,
        skinned: bool,
    ) -> Option<Self::Mesh>;
    fn vertices(&mut self, mesh: Self::Mesh, start: usize) -> &mut [Vertex];
    fn indices(&mut self, mesh: Self::Mesh, start: usize) -> &mut [Self::Index];
    fn written(&mut self, mesh: Self::Mesh, len: usize);
    fn counts(&self, mesh: Self::Mesh) -> (usize, usize);
    fn read_vertices(&mut self, mesh: Self::Mesh, start: usize) -> &[Vertex];
    fn read_indices(&mut self, mesh: Self::Mesh, start: usize) -> &[Self::Index];
    fn free(&mut self, mesh: Self::Mesh);
}

struct Unwritten {
    vertices: usize,
    indices: usize,
    written: usize,
    summed: Option<Vec<Vec3>>,
    cut: Option<Cut>,
}

struct Cached<M> {
    mesh: Option<M>,
    unwritten: Option<Box<Unwritten>>,
    revision: u64,
    bind_pose: Vec<Vertex>,
    retry: Option<u64>,
    grid: Option<Grid>,
    parts: Vec<Part>,
    seen: Option<u64>,
}

pub struct MeshCache<M> {
    meshes: HashMap<u64, Cached<M>>,
    frames: u64,
    unfinished: VecDeque<MeshId>,
    uploaded: Vec<MeshId>,
}

impl<M> Default for MeshCache<M> {
    fn default() -> Self {
        Self {
            meshes: HashMap::new(),
            frames: 0,
            unfinished: VecDeque::new(),
            uploaded: Vec::new(),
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
        self.refresh(gpu, assets, id, grid)?;
        self.write(gpu, assets, id, &mut || true);
        self.meshes.get_mut(&id.0)?.seen = Some(self.frames);
        self.cached(id)
    }

    pub fn warm<G: Gpu<Mesh = M>>(
        &mut self,
        gpu: &mut G,
        assets: &AssetStore,
        id: MeshId,
        grid: Option<Grid>,
    ) {
        let in_view = self
            .meshes
            .get(&id.0)
            .and_then(|c| c.seen)
            .is_some_and(|frame| frame + 1 >= self.frames);
        if !in_view && self.refresh(gpu, assets, id, grid) == Some(true) {
            self.unfinished.retain(|&waiting| waiting != id);
            self.unfinished.push_back(id);
            while self.unfinished.len() > 1 && self.waiting() > WAITING {
                if let Some(oldest) = self.unfinished.pop_front() {
                    self.write(gpu, assets, oldest, &mut || true);
                }
            }
        }
    }

    fn waiting(&self) -> usize {
        self.unfinished
            .iter()
            .filter_map(|id| self.meshes.get(&id.0)?.unwritten.as_ref())
            .map(|unwritten| unwritten.vertices)
            .sum()
    }

    pub fn advance<G: Gpu<Mesh = M>>(
        &mut self,
        gpu: &mut G,
        assets: &AssetStore,
        mut more: impl FnMut() -> bool,
    ) {
        while let Some(&id) = self.unfinished.front() {
            let whole = self.write(gpu, assets, id, &mut more);
            if whole == Some(false) {
                break;
            }
            self.unfinished.pop_front();
            if whole.is_some() && !more() {
                break;
            }
        }
    }

    fn write<G: Gpu<Mesh = M>>(
        &mut self,
        gpu: &mut G,
        assets: &AssetStore,
        id: MeshId,
        more: &mut dyn FnMut() -> bool,
    ) -> Option<bool> {
        let cached = self
            .meshes
            .get_mut(&id.0)
            .filter(|c| c.revision == assets.meshes.revision(id))?;
        let (mesh, unwritten, data) = (
            cached.mesh?,
            cached.unwritten.as_mut()?,
            assets.meshes.get(id)?,
        );
        if !write(gpu, data, mesh, unwritten, more) {
            return Some(false);
        }
        cached.unwritten = None;
        if data.positions.len() >= LARGE && !data.is_skinned() && !data.has_morph_targets() {
            self.uploaded.push(id);
        }
        Some(true)
    }

    pub fn release_uploaded(&mut self, assets: &mut AssetStore) {
        for id in self.uploaded.drain(..) {
            if self.meshes.get(&id.0).is_some_and(|c| {
                c.mesh.is_some()
                    && c.unwritten.is_none()
                    && c.revision == assets.meshes.revision(id)
            }) {
                assets.meshes.release_vertices(id);
            }
        }
    }

    pub fn restore<G: Gpu<Mesh = M>>(
        &mut self,
        gpu: &mut G,
        assets: &mut AssetStore,
        id: MeshId,
        grid: Option<Grid>,
    ) {
        if grid.is_none() || !assets.meshes.vertices_released(id) {
            return;
        }
        let Some(mesh) = self
            .meshes
            .get(&id.0)
            .filter(|c| c.grid != grid)
            .and_then(|c| c.mesh)
        else {
            return;
        };
        let Some(data) = assets.meshes.get_mut(id) else {
            return;
        };
        let (vertices, indices) = gpu.counts(mesh);
        data.positions.reserve_exact(vertices);
        data.uv0.reserve_exact(vertices);
        data.colors.reserve_exact(vertices);
        data.normals.reserve_exact(vertices);
        data.indices.reserve_exact(indices);
        while data.positions.len() < vertices {
            let part = gpu.read_vertices(mesh, data.positions.len());
            data.positions
                .extend(part.iter().map(|v| Vec3::from(v.position)));
            data.uv0.extend(part.iter().map(|v| Vec2::from(v.uv)));
            data.colors.extend(part.iter().map(|v| G::linear(v.color)));
            data.normals
                .extend(part.iter().map(|v| unpack_normal(v.normal)));
        }
        while data.indices.len() < indices {
            let part = gpu.read_indices(mesh, data.indices.len());
            data.indices.extend(part.iter().map(|&i| i.into()));
        }
        data.indexed = indices > 0;
    }

    fn refresh<G: Gpu<Mesh = M>>(
        &mut self,
        gpu: &mut G,
        assets: &AssetStore,
        id: MeshId,
        grid: Option<Grid>,
    ) -> Option<bool> {
        let revision = assets.meshes.revision(id);
        if assets.meshes.vertices_released(id)
            && let Some(cached) = self.meshes.get_mut(&id.0).filter(|c| c.mesh.is_some())
        {
            cached.revision = revision;
            return Some(false);
        }
        let current = self.meshes.get(&id.0).is_some_and(|c| {
            c.revision == revision
                && c.retry.is_none_or(|frame| frame > self.frames)
                && (grid.is_none() || c.grid == grid)
        });
        if !current {
            self.upload(gpu, assets, id, revision, grid)?;
        }
        Some(!current)
    }

    pub fn cached(&self, id: MeshId) -> Option<(M, &[Vertex], &[Part])> {
        let cached = self.meshes.get(&id.0).filter(|c| c.unwritten.is_none())?;
        Some((cached.mesh?, &cached.bind_pose, &cached.parts))
    }

    pub fn parts(&self, id: MeshId, grid: Grid) -> &[Part] {
        self.meshes
            .get(&id.0)
            .filter(|c| c.grid == Some(grid))
            .map_or(&[], |c| &c.parts)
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
        if data.positions.len() >= LARGE {
            self.evict(gpu, assets);
        }
        let (mut mesh, mut unwritten, mut retry) = (None, None, None);
        let (mut bind_pose, mut parts) = (Vec::new(), Vec::new());
        match index_count::<G::Index>(data) {
            Ok(indices) => {
                let skinned = data.is_skinned();
                if skinned {
                    bind_pose = vec![Vertex::default(); data.positions.len()];
                    write_vertices(data, G::color, &mut bind_pose);
                }
                let summed = if skinned { None } else { summed_normals(data) };
                let corners = Corners {
                    mesh: data,
                    color: G::color,
                    summed: summed.as_deref(),
                };
                let mut cut = grid.filter(|_| !skinned).map(|grid| {
                    Cut::new(&corners, &grid, indices.unwrap_or(data.positions.len()) / 3)
                });
                let whole = cut.as_ref().is_none_or(Cut::whole);
                if let Some(cut) = &mut cut {
                    parts = std::mem::take(&mut cut.parts);
                }
                let cut = cut.filter(|_| !whole);
                let (vertices, indices) =
                    cut.as_ref().map_or((data.positions.len(), indices), |cut| {
                        (cut.vertices(), None)
                    });
                mesh = gpu.create(vertices, indices, skinned);
                if mesh.is_none() {
                    self.evict(gpu, assets);
                    mesh = gpu.create(vertices, indices, skinned);
                }
                unwritten = mesh.map(|_| {
                    Box::new(Unwritten {
                        vertices: if skinned { 0 } else { vertices },
                        indices: indices.unwrap_or(0),
                        written: 0,
                        summed,
                        cut,
                    })
                });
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
                unwritten,
                revision,
                bind_pose,
                retry,
                grid,
                parts,
                seen: None,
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

fn write<G: Gpu>(
    gpu: &mut G,
    data: &MeshData,
    mesh: G::Mesh,
    unwritten: &mut Unwritten,
    more: &mut dyn FnMut() -> bool,
) -> bool {
    let Unwritten {
        vertices,
        indices,
        written,
        summed,
        cut,
    } = unwritten;
    let colors = Colors::for_mesh(data, G::color);
    let corners = Corners {
        mesh: data,
        color: |c| colors.get(c),
        summed: summed.as_deref(),
    };
    while *written < *vertices {
        let (room, mut len, mut time) = (gpu.vertices(mesh, *written), 0, true);
        for slice in room.chunks_mut(SLICE) {
            match cut {
                Some(cut) => cut.write(&corners, *written + len, slice),
                None => {
                    write_vertices_from(data, &colors, summed.as_deref(), *written + len, slice)
                }
            }
            len += slice.len();
            time = *written + len == *vertices + *indices || more();
            if !time {
                break;
            }
        }
        gpu.written(mesh, len);
        *written += len;
        if !time {
            return false;
        }
    }
    while *written < *vertices + *indices {
        let start = *written - *vertices;
        let room = gpu.indices(mesh, start);
        write_indices(data, start, room);
        let len = room.len();
        gpu.written(mesh, len);
        *written += len;
        if *written < *vertices + *indices && !more() {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::{Mutex, Once};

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

        fn linear(color: [u8; 4]) -> Vec4 {
            Vec4::from(color.map(|c| (f32::from(c) + 0.5) / 255.0))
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

        fn written(&mut self, _: u32, len: usize) {
            self.parts += 1;
            match self.pending.take().unwrap() {
                (false, start) => {
                    self.last.0[start..start + len].copy_from_slice(&self.staging.0[..len])
                }
                (true, start) => self.last.1.as_mut().unwrap()[start..start + len]
                    .copy_from_slice(&self.staging.1[..len]),
            }
        }

        fn counts(&self, mesh: u32) -> (usize, usize) {
            assert_eq!(mesh, self.next, "only the last mesh is kept");
            (self.last.0.len(), self.last.1.as_ref().map_or(0, Vec::len))
        }

        fn read_vertices(&mut self, _: u32, start: usize) -> &[Vertex] {
            &self.last.0[start..start + self.part_len(self.last.0.len() - start)]
        }

        fn read_indices(&mut self, _: u32, start: usize) -> &[u16] {
            let indices = self.last.1.as_ref().unwrap();
            &indices[start..start + self.part_len(indices.len() - start)]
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
    fn a_large_mesh_first_frees_the_removed_ones() {
        let mut assets = AssetStore::new();
        let [old, small, large] =
            [LARGE, 3, LARGE].map(|count| assets.meshes.insert(wavy(count as u32)));
        let mut gpu = Fake {
            room: 8,
            ..Default::default()
        };
        let mut cache = MeshCache::default();
        assert!(cache.get(&mut gpu, &assets, old, None).is_some());
        assets.meshes.remove(old);
        assert!(cache.get(&mut gpu, &assets, small, None).is_some());
        assert_eq!(gpu.live, [1, 2]);
        assert!(cache.get(&mut gpu, &assets, large, None).is_some());
        assert_eq!(gpu.live, [2, 3]);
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

    fn wavy(count: u32) -> MeshData {
        let positions = (0..count)
            .map(|i| Vec3::new(i as f32, (i * i % 7) as f32, (i % 3) as f32))
            .collect();
        MeshData {
            positions,
            indices: (0..count / 3 * 3).rev().collect(),
            indexed: true,
            ..Default::default()
        }
    }

    #[test]
    fn a_warmed_mesh_comes_in_slices_and_is_drawn_and_released_only_once_it_is_whole() {
        let mut assets = AssetStore::new();
        let id = assets.meshes.insert(wavy(LARGE as u32));
        let mut whole = Fake {
            room: 1,
            ..Default::default()
        };
        assert!(
            MeshCache::default()
                .get(&mut whole, &assets, id, None)
                .is_some()
        );
        let mut gpu = Fake {
            room: 1,
            part: 1000,
            ..Default::default()
        };
        let mut cache = MeshCache::default();
        cache.warm(&mut gpu, &assets, id, None);
        assert_eq!(gpu.parts, 0, "a warmed mesh is only made room for");
        let mut frames = 0;
        while cache.cached(id).is_none() {
            cache.warm(&mut gpu, &assets, id, None);
            let mut slices = 0;
            cache.advance(&mut gpu, &assets, || {
                slices += 1;
                slices < 3
            });
            cache.release_uploaded(&mut assets);
            frames += 1;
            assert_eq!(
                assets.meshes.vertices_released(id),
                cache.cached(id).is_some()
            );
        }
        assert_eq!(
            (frames, gpu.tries),
            (7, 1),
            "16 slices of vertices and 5 of indices, three a frame"
        );
        assert!(gpu.last == whole.last);
        cache.advance(&mut gpu, &assets, || panic!("nothing left to write"));
    }

    #[test]
    fn warmed_meshes_past_the_limit_finish_oldest_first_so_their_copies_do_not_pile_up() {
        for (count, waiting) in [(3000, [false, true, true]), (9000, [false, false, true])] {
            let mut assets = AssetStore::new();
            let ids = [0; 3].map(|_| assets.meshes.insert(wavy(count)));
            let mut gpu = Fake {
                room: 3,
                ..Default::default()
            };
            let mut cache = MeshCache::default();
            for id in ids {
                cache.warm(&mut gpu, &assets, id, None);
            }
            assert_eq!(
                ids.map(|id| cache.cached(id).is_none()),
                waiting,
                "{count} vertices each"
            );
        }
    }

    #[test]
    fn a_mesh_that_changes_every_frame_waits_once_and_lets_the_others_finish() {
        let mut assets = AssetStore::new();
        let [changing, still] = [0; 2].map(|_| assets.meshes.insert(wavy(900)));
        let mut gpu = Fake {
            room: 2,
            ..Default::default()
        };
        let mut cache = MeshCache::default();
        for _ in 0..8 {
            assets.meshes.get_mut(changing).unwrap();
            for id in [changing, still] {
                cache.warm(&mut gpu, &assets, id, None);
            }
            cache.advance(&mut gpu, &assets, || false);
            cache.end_frame();
        }
        assert!(cache.cached(still).is_some());
        assert_eq!(cache.unfinished.len(), 1);
    }

    #[test]
    fn a_draw_out_of_view_leaves_a_mesh_in_view_as_it_is_cut() {
        let grid = |tile: f32| Grid {
            size: Vec2::splat(128.0),
            tile: Vec2::splat(tile),
            columns: (128.0 / tile) as u32,
            rows: (128.0 / tile) as u32,
        };
        let (seen, hidden) = (grid(64.0), grid(32.0));
        let mut assets = AssetStore::new();
        let id = assets.meshes.insert(wavy(900));
        let mut gpu = Fake {
            room: 1,
            ..Default::default()
        };
        let mut cache = MeshCache::default();
        for _ in 0..3 {
            assert!(cache.get(&mut gpu, &assets, id, Some(seen)).is_some());
            cache.warm(&mut gpu, &assets, id, Some(hidden));
            cache.advance(&mut gpu, &assets, || false);
            assert!(cache.cached(id).is_some(), "still drawn");
            assert!(!cache.parts(id, seen).is_empty());
            assert!(cache.parts(id, hidden).is_empty(), "cut for another image");
            cache.end_frame();
        }
        assert_eq!(gpu.tries, 1);
        cache.end_frame();
        cache.warm(&mut gpu, &assets, id, Some(hidden));
        assert_eq!(gpu.tries, 2, "cut again once out of view");
        assert!(!cache.parts(id, hidden).is_empty());
    }

    #[test]
    fn a_mesh_replaced_while_it_waits_is_left_for_its_next_use() {
        let mut assets = AssetStore::new();
        let [replaced, next] = [9000, 3000].map(|count| assets.meshes.insert(wavy(count)));
        let mut gpu = Fake {
            room: 2,
            ..Default::default()
        };
        let mut cache = MeshCache::default();
        cache.warm(&mut gpu, &assets, replaced, None);
        *assets.meshes.get_mut(replaced).unwrap() = wavy(900);
        cache.warm(&mut gpu, &assets, next, None);
        assert_eq!((gpu.parts, cache.cached(replaced).is_none()), (0, true));
        assert!(cache.get(&mut gpu, &assets, replaced, None).is_some());
        assert_eq!(gpu.last.0.len(), 900);
    }

    #[test]
    fn an_unfinished_mesh_finishes_when_seen_and_starts_over_when_its_asset_changes() {
        let mut assets = AssetStore::new();
        let [seen, changed, gone] = [0; 3].map(|_| assets.meshes.insert(wavy(900)));
        let mut gpu = Fake {
            room: 8,
            ..Default::default()
        };
        let mut cache = MeshCache::default();
        cache.begin_frame(&mut gpu, &assets);
        cache.warm(&mut gpu, &assets, seen, None);
        cache.advance(&mut gpu, &assets, || false);
        assert!(cache.cached(seen).is_none());
        assert_eq!(
            cache.get(&mut gpu, &assets, seen, None).map(|m| m.0),
            Some(1),
            "the rest at once"
        );
        let last = std::mem::take(&mut gpu.last);
        assert_eq!(
            cache.get(&mut gpu, &assets, seen, None).map(|m| m.0),
            Some(1)
        );
        let mut whole = Fake {
            room: 1,
            ..Default::default()
        };
        assert!(
            MeshCache::default()
                .get(&mut whole, &assets, seen, None)
                .is_some()
        );
        assert!(last == whole.last);

        cache.warm(&mut gpu, &assets, gone, None);
        cache.advance(&mut gpu, &assets, || false);
        assets.meshes.remove(gone);
        cache.warm(&mut gpu, &assets, changed, None);
        cache.advance(&mut gpu, &assets, || false);
        assets.meshes.get_mut(changed).unwrap().positions[2] = Vec3::NEG_Y;
        cache.advance(&mut gpu, &assets, || panic!("neither goes on by itself"));
        cache.warm(&mut gpu, &assets, changed, None);
        cache.advance(&mut gpu, &assets, || true);
        assert_eq!(cache.cached(changed).map(|m| m.0), Some(4));
        assert_eq!(gpu.last.0[2].position, [0.0, -1.0, 0.0]);
        for _ in 0..EVICT_EVERY_FRAMES {
            cache.end_frame();
        }
        cache.begin_frame(&mut gpu, &assets);
        assert_eq!(gpu.live, [1, 4]);
    }

    struct XorShift(u32);

    impl XorShift {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0
        }
    }

    #[test]
    fn remembered_colors_come_back_as_the_backend_encodes_them() {
        let encode = |c: Vec4| {
            let h = c
                .to_array()
                .map(f32::to_bits)
                .iter()
                .fold(0x811c_9dc5u32, |h, &b| (h ^ b).wrapping_mul(0x0100_0193));
            h.to_le_bytes()
        };
        let calls = Cell::new(0);
        let painted = MeshData {
            colors: vec![Vec4::X],
            ..Default::default()
        };
        let colors = Colors::for_mesh(&painted, |c| {
            calls.set(calls.get() + 1);
            encode(c)
        });
        let mut rng = XorShift(0x2545_f491);
        let gray = |v: f32| Vec4::new(v, v, v, 1.0);
        let grays: Vec<Vec4> = (0..64)
            .map(|_| gray(f32::from_bits(rng.next() % 0x3f80_0001)))
            .collect();
        let gets = 60_000;
        for _ in 0..gets / 3 {
            let c = grays[rng.next() as usize % grays.len()];
            for _ in 0..3 {
                assert_eq!(colors.get(c), encode(c), "{c:?}");
            }
        }
        assert!(
            calls.get() < gets / 10,
            "{} encodes for {gets} colors",
            calls.get()
        );
        let special = [
            0.0,
            -0.0,
            1.0,
            f32::NAN,
            -f32::NAN,
            f32::from_bits(0x7fc0_0001),
            f32::INFINITY,
            f32::MIN_POSITIVE,
            1e-40,
        ];
        let mut palette: Vec<Vec4> = special.iter().map(|&v| gray(v)).collect();
        palette.extend(special.iter().map(|&v| Vec4::new(0.5, v, 0.25, 1.0)));
        palette.extend((0..600).map(|_| gray(f32::from_bits(rng.next() % 0x3f80_0001))));
        palette.extend(
            (0..200).map(|_| Vec4::from_array([0; 4].map(|_: u8| f32::from_bits(rng.next())))),
        );
        for _ in 0..200_000 {
            let c = palette[rng.next() as usize % palette.len()];
            assert_eq!(colors.get(c), encode(c), "{c:?}");
        }
    }

    #[test]
    fn meshes_upload_with_the_colors_and_normals_of_the_cpu_copy() {
        let mut rng = XorShift(7);
        let mut unit = || (rng.next() % 1000) as f32 / 999.0;
        let palette: Vec<Vec4> = (0..400)
            .map(|_| Vec4::new(unit(), unit(), unit(), 1.0))
            .collect();
        let count = 3 * 2000 + 2;
        let positions: Vec<Vec3> = (0..count)
            .map(|_| Vec3::new(unit(), unit(), unit()) * 64.0)
            .collect();
        let colors = (0..count)
            .map(|i| palette[(i * 7 + i / 5) % palette.len()])
            .collect();
        let mesh = MeshData {
            positions,
            colors,
            ..Default::default()
        };
        let mut assets = AssetStore::new();
        let id = assets.meshes.insert(mesh.clone());
        let mut gpu = Fake {
            room: 1,
            part: 1000,
            ..Default::default()
        };
        assert!(
            MeshCache::default()
                .get(&mut gpu, &assets, id, None)
                .is_some()
        );
        let face = |i: usize| {
            let (p, first) = (&mesh.positions, i / 3 * 3);
            if first + 2 < p.len() {
                (p[first + 1] - p[first]).cross(p[first + 2] - p[first])
            } else {
                Vec3::ZERO
            }
        };
        let expected: Vec<Vertex> = (0..count)
            .map(|i| Vertex {
                position: mesh.positions[i].to_array(),
                uv: [0.0; 2],
                color: Fake::color(mesh.colors[i]),
                normal: pack_normal(face(i)),
            })
            .collect();
        assert!(
            gpu.last.0 == expected,
            "parts of 1000 start inside a triangle"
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

    #[test]
    fn a_failed_recut_keeps_the_vertices_for_the_next_try() {
        let mut assets = AssetStore::new();
        let id = assets.meshes.insert(large_mesh());
        let mut gpu = Fake {
            room: 1,
            ..Default::default()
        };
        let mut cache = MeshCache::default();
        assert!(cache.get(&mut gpu, &assets, id, None).is_some());
        gpu.room = 0;
        assert!(cache.get(&mut gpu, &assets, id, halves()).is_none());
        cache.release_uploaded(&mut assets);
        assert!(!assets.meshes.vertices_released(id));
        cache.end_frame();
        gpu.room = 1;
        assert!(cache.get(&mut gpu, &assets, id, halves()).is_some());
    }

    #[test]
    fn large_static_meshes_leave_their_vertices_on_the_gpu_alone() {
        let mut assets = AssetStore::new();
        let skinned = MeshData {
            joints: vec![[0; 4]; LARGE],
            weights: vec![Vec4::X; LARGE],
            ..large_mesh()
        };
        let [big, small, skinned] =
            [large_mesh(), triangle(), skinned].map(|mesh| assets.meshes.insert(mesh));
        let mut gpu = Fake {
            room: 8,
            ..Default::default()
        };
        let mut cache = MeshCache::default();
        for id in [big, small, skinned] {
            assert!(cache.get(&mut gpu, &assets, id, None).is_some());
        }
        cache.release_uploaded(&mut assets);
        let vertices = |id| assets.meshes.get(id).unwrap().positions.len();
        assert_eq!([big, small, skinned].map(vertices), [0, 3, LARGE]);
        gpu.tries = 0;
        assert_eq!(
            cache.get(&mut gpu, &assets, big, None).map(|m| m.0),
            Some(1)
        );
        assert_eq!(gpu.tries, 0, "not uploaded again");
    }

    #[test]
    fn a_released_mesh_keeps_its_gpu_copy_until_it_gets_new_vertices() {
        let mut assets = AssetStore::new();
        let id = assets.meshes.insert(large_mesh());
        let mut gpu = Fake {
            room: 1,
            ..Default::default()
        };
        let mut cache = MeshCache::default();
        assert!(cache.get(&mut gpu, &assets, id, None).is_some());
        cache.release_uploaded(&mut assets);
        assets.meshes.get_mut(id).unwrap().name = "renamed".into();
        assert_eq!(cache.get(&mut gpu, &assets, id, None).map(|m| m.0), Some(1));
        *assets.meshes.get_mut(id).unwrap() = triangle();
        assert_eq!(cache.get(&mut gpu, &assets, id, None).map(|m| m.0), Some(2));
        assert_eq!((gpu.last.0.len(), &gpu.live[..]), (3, &[2][..]));
    }

    #[test]
    fn a_released_mesh_is_cut_from_its_gpu_copy_when_it_meets_another_grid() {
        let corners = [
            Vec2::new(0.1, 0.1),
            Vec2::new(0.9, 0.1),
            Vec2::new(0.1, 0.4),
            Vec2::new(0.6, 0.6),
        ];
        let mesh = MeshData {
            normals: (0..LARGE).map(|i| [Vec3::X, Vec3::NEG_Z][i % 2]).collect(),
            uv0: (0..LARGE).map(|i| corners[i % 4]).collect(),
            colors: (0..LARGE)
                .map(|i| Vec4::new((i % 5) as f32 / 4.0, 0.5, 0.0, 1.0))
                .collect(),
            ..wavy(LARGE as u32)
        };
        let flat = MeshData {
            indices: Vec::new(),
            indexed: false,
            ..mesh.clone()
        };
        for mesh in [mesh, flat] {
            let mut assets = AssetStore::new();
            let [kept, released] = [mesh.clone(), mesh].map(|mesh| assets.meshes.insert(mesh));
            let upload = |cache: &mut MeshCache<u32>, gpu: &mut Fake, assets: &_, id, grid| {
                let parts = cache.get(gpu, assets, id, grid).unwrap().2.to_vec();
                (gpu.last.clone(), parts)
            };
            let new = || Fake {
                room: 1,
                part: 1000,
                ..Default::default()
            };
            let expected = upload(
                &mut MeshCache::default(),
                &mut new(),
                &assets,
                kept,
                halves(),
            );
            assert!(expected.1.len() > 1);
            let (mut gpu, mut cache) = (new(), MeshCache::default());
            upload(&mut cache, &mut gpu, &assets, released, None);
            cache.release_uploaded(&mut assets);
            cache.restore(&mut gpu, &mut assets, released, None);
            assert!(assets.meshes.vertices_released(released), "no cut to make");
            cache.restore(&mut gpu, &mut assets, released, halves());
            assert!(upload(&mut cache, &mut gpu, &assets, released, halves()) == expected);
            cache.release_uploaded(&mut assets);
            cache.restore(&mut gpu, &mut assets, released, halves());
            assert!(assets.meshes.vertices_released(released), "cut that way");
        }
    }

    #[test]
    fn colors_come_back_from_the_gpu_as_they_were_packed() {
        for c in 0..=255 {
            let color = [c, 255 - c, c / 2, c];
            let [r, g, b, a] = unpack_color(color).to_array();
            assert_eq!(
                ember_quad2d::draw::rgba32(ember_core::Color { r, g, b, a }).to_le_bytes(),
                color
            );
        }
    }

    fn large_mesh() -> MeshData {
        MeshData {
            positions: vec![Vec3::X; LARGE],
            ..Default::default()
        }
    }

    fn halves() -> Option<Grid> {
        Some(Grid {
            size: Vec2::splat(256.0),
            tile: Vec2::splat(128.0),
            columns: 2,
            rows: 2,
        })
    }
}
