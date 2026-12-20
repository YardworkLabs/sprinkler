use ember_core::ember_gfx::{MeshData, Vec2, Vec3};

use crate::mesh_cache::{Vertex, pack_normal, unpack_normal};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grid {
    pub size: Vec2,
    pub tile: Vec2,
    pub columns: u32,
    pub rows: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub tile: u32,
    pub first: u32,
    pub count: u32,
}

const PIECE: u32 = 1 << 31;

impl Grid {
    fn span(&self, axis: usize, low: f32, high: f32) -> (u32, u32) {
        let snap = |p: f32| {
            if (p - p.round()).abs() < 1e-3 {
                p.round()
            } else {
                p
            }
        };
        let (side, count) = if axis == 0 {
            (self.tile.x, self.columns)
        } else {
            (self.tile.y, self.rows)
        };
        let last = count.saturating_sub(1) as f32;
        let first = (snap(low) / side).floor().clamp(0.0, last);
        (
            first as u32,
            ((snap(high) / side).ceil() - 1.0).clamp(first, last) as u32,
        )
    }

    fn cells(&self, uv: [[f32; 2]; 3]) -> [(u32, u32); 2] {
        [0, 1].map(|axis| {
            let size = self.size[axis];
            let (low, high) = uv.iter().fold((f32::MAX, f32::MIN), |(low, high), c| {
                (low.min(c[axis] * size), high.max(c[axis] * size))
            });
            self.span(axis, low, high)
        })
    }
}

pub(crate) struct Corners<'a, C> {
    pub mesh: &'a MeshData,
    pub color: C,
    pub summed: Option<Vec<Vec3>>,
}

impl<C: Fn(ember_core::ember_gfx::Vec4) -> [u8; 4]> Corners<'_, C> {
    fn indices(&self, t: usize) -> [usize; 3] {
        if self.mesh.is_indexed() {
            [0, 1, 2].map(|k| self.mesh.indices[3 * t + k] as usize)
        } else {
            [3 * t, 3 * t + 1, 3 * t + 2]
        }
    }

    fn uv(&self, t: usize) -> [[f32; 2]; 3] {
        self.indices(t)
            .map(|i| self.mesh.uv0.get(i).map_or([0.0; 2], |uv| uv.to_array()))
    }

    fn triangle(&self, t: usize) -> [Vertex; 3] {
        let m = self.mesh;
        let [a, b, c] = self.indices(t);
        let p = &m.positions;
        let face = (p[b] - p[a]).cross(p[c] - p[a]);
        [a, b, c].map(|i| Vertex {
            position: p[i].to_array(),
            uv: m.uv0.get(i).map_or([0.0; 2], |uv| uv.to_array()),
            color: m.colors.get(i).map_or([255; 4], |&c| (self.color)(c)),
            normal: pack_normal(if m.normals.len() == p.len() {
                m.normals[i]
            } else {
                self.summed.as_ref().map_or(face, |summed| summed[i])
            }),
        })
    }
}

pub(crate) struct Cut {
    pub parts: Vec<Part>,
    order: Vec<u32>,
    pieces: Vec<[Vertex; 3]>,
}

impl Cut {
    pub fn new<C: Fn(ember_core::ember_gfx::Vec4) -> [u8; 4]>(
        corners: &Corners<'_, C>,
        grid: &Grid,
        triangles: usize,
    ) -> Cut {
        let mut cut = Cut {
            parts: Vec::new(),
            order: Vec::with_capacity(triangles),
            pieces: Vec::new(),
        };
        let mut scratch = (Vec::new(), Vec::new());
        for t in 0..triangles {
            let cells @ [(c0, c1), (r0, r1)] = grid.cells(corners.uv(t));
            if c0 == c1 && r0 == r1 {
                cut.push(r0 * grid.columns + c0, t as u32);
                continue;
            }
            let triangle = corners.triangle(t);
            for column in c0..=c1 {
                let bounds = |c: u32, first: u32, last: u32, side: f32| {
                    (
                        (c > first).then_some(c as f32 * side),
                        (c < last).then_some((c + 1) as f32 * side),
                    )
                };
                clip(
                    &triangle,
                    &mut scratch.0,
                    0,
                    grid.size.x,
                    bounds(column, cells[0].0, cells[0].1, grid.tile.x),
                );
                for row in r0..=r1 {
                    clip(
                        &scratch.0,
                        &mut scratch.1,
                        1,
                        grid.size.y,
                        bounds(row, cells[1].0, cells[1].1, grid.tile.y),
                    );
                    for k in 1..scratch.1.len().saturating_sub(1) {
                        cut.pieces
                            .push([scratch.1[0], scratch.1[k], scratch.1[k + 1]]);
                        cut.push(
                            row * grid.columns + column,
                            PIECE | (cut.pieces.len() - 1) as u32,
                        );
                    }
                }
            }
        }
        cut
    }

    fn push(&mut self, tile: u32, triangle: u32) {
        let first = 3 * self.order.len() as u32;
        self.order.push(triangle);
        match self.parts.last_mut() {
            Some(part) if part.tile == tile => part.count += 3,
            _ => self.parts.push(Part {
                tile,
                first,
                count: 3,
            }),
        }
    }

    pub fn whole(&self) -> bool {
        self.pieces.is_empty() && self.parts.len() <= 1
    }

    pub fn vertices(&self) -> usize {
        3 * self.order.len()
    }

    pub fn write<C: Fn(ember_core::ember_gfx::Vec4) -> [u8; 4]>(
        &self,
        corners: &Corners<'_, C>,
        start: usize,
        out: &mut [Vertex],
    ) {
        let mut last = (u32::MAX, [Vertex::default(); 3]);
        for (slot, k) in out.iter_mut().zip(start..) {
            let triangle = self.order[k / 3];
            if last.0 != triangle {
                last = (
                    triangle,
                    if triangle & PIECE != 0 {
                        self.pieces[(triangle & !PIECE) as usize]
                    } else {
                        corners.triangle(triangle as usize)
                    },
                );
            }
            *slot = last.1[k % 3];
        }
    }
}

fn clip(
    from: &[Vertex],
    to: &mut Vec<Vertex>,
    axis: usize,
    size: f32,
    (low, high): (Option<f32>, Option<f32>),
) {
    to.clear();
    to.extend_from_slice(from);
    let mut scratch = Vec::with_capacity(from.len() + 2);
    for (bound, keep_above) in [(low, true), (high, false)] {
        let Some(bound) = bound else { continue };
        let inside = |v: &Vertex| (v.uv[axis] * size >= bound) == keep_above;
        scratch.clear();
        for (i, a) in to.iter().enumerate() {
            let b = &to[(i + 1) % to.len()];
            if inside(a) {
                scratch.push(*a);
            }
            if inside(a) != inside(b) {
                let t = (bound - a.uv[axis] * size) / ((b.uv[axis] - a.uv[axis]) * size);
                let mut v = lerp(a, b, t);
                v.uv[axis] = bound / size;
                scratch.push(v);
            }
        }
        std::mem::swap(to, &mut scratch);
    }
}

fn lerp(a: &Vertex, b: &Vertex, t: f32) -> Vertex {
    let mix = |x: f32, y: f32| x + (y - x) * t;
    Vertex {
        position: std::array::from_fn(|i| mix(a.position[i], b.position[i])),
        uv: std::array::from_fn(|i| mix(a.uv[i], b.uv[i])),
        color: std::array::from_fn(|i| {
            mix(f32::from(a.color[i]), f32::from(b.color[i])).round() as u8
        }),
        normal: pack_normal(unpack_normal(a.normal).lerp(unpack_normal(b.normal), t)),
    }
}

#[cfg(test)]
mod tests {
    use ember_core::ember_gfx::Vec4;

    use super::*;

    fn grid() -> Grid {
        Grid {
            size: Vec2::new(300.0, 200.0),
            tile: Vec2::new(128.0, 128.0),
            columns: 3,
            rows: 2,
        }
    }

    fn mesh(uv: &[[f32; 2]]) -> MeshData {
        let texel = |[x, y]: [f32; 2]| Vec2::new(x / 300.0, y / 200.0);
        MeshData {
            positions: uv.iter().map(|&[x, y]| Vec3::new(x, y, 0.0)).collect(),
            uv0: uv.iter().copied().map(texel).collect(),
            ..Default::default()
        }
    }

    fn cut(mesh: &MeshData) -> (Cut, Vec<Vertex>) {
        let corners = Corners {
            mesh,
            color: |_: Vec4| [255; 4],
            summed: None,
        };
        let cut = Cut::new(&corners, &grid(), mesh.positions.len() / 3);
        let mut out = vec![Vertex::default(); cut.vertices()];
        cut.write(&corners, 0, &mut out);
        (cut, out)
    }

    fn area(t: &[Vertex]) -> f32 {
        let p = |i: usize| Vec2::new(t[i].uv[0] * 300.0, t[i].uv[1] * 200.0);
        (p(1) - p(0)).perp_dot(p(2) - p(0)).abs() / 2.0
    }

    #[test]
    fn triangles_inside_one_tile_stay_whole_and_runs_keep_their_order() {
        let (whole, _) = cut(&mesh(&[[256.0, 128.0], [300.0, 128.0], [256.0, 200.0]]));
        assert!(whole.whole(), "up to the image's edges");
        assert_eq!(
            whole.parts,
            [Part {
                tile: 5,
                first: 0,
                count: 3
            }]
        );
        let (runs, out) = cut(&mesh(&[
            [0.0, 0.0],
            [10.0, 0.0],
            [0.0, 10.0],
            [130.0, 0.0],
            [140.0, 0.0],
            [130.0, 10.0],
            [5.0, 5.0],
            [6.0, 5.0],
            [5.0, 6.0],
        ]));
        assert!(!runs.whole());
        let parts: Vec<_> = runs
            .parts
            .iter()
            .map(|p| (p.tile, p.first, p.count))
            .collect();
        assert_eq!(
            parts,
            [(0, 0, 3), (1, 3, 3), (0, 6, 3)],
            "the third triangle draws after the second, not with the first"
        );
        assert_eq!(out[3].position, [130.0, 0.0, 0.0]);
    }

    #[test]
    fn a_triangle_across_tile_edges_is_cut_into_pieces_inside_each_tile() {
        let (cut, out) = cut(&mesh(&[[100.0, 100.0], [200.0, 100.0], [100.0, 180.0]]));
        let tiles: Vec<_> = cut.parts.iter().map(|p| p.tile).collect();
        assert_eq!(tiles, [0, 3, 1, 4]);
        let total: f32 = out.chunks(3).map(area).sum();
        assert!(
            (total - 4000.0).abs() < 0.5,
            "the pieces cover the triangle: {total}"
        );
        for part in &cut.parts {
            let (column, row) = (part.tile % 3, part.tile / 3);
            for v in &out[part.first as usize..][..part.count as usize] {
                let (x, y) = (v.uv[0] * 300.0, v.uv[1] * 200.0);
                assert!(
                    (column * 128) as f32 - 1e-3 <= x && x <= ((column + 1) * 128) as f32 + 1e-3,
                    "{x} in column {column}"
                );
                assert!(
                    (row * 128) as f32 - 1e-3 <= y && y <= ((row + 1) * 128) as f32 + 1e-3,
                    "{y} in row {row}"
                );
                assert!(
                    (v.position[0] - x).abs() < 1e-2 && (v.position[1] - y).abs() < 1e-2,
                    "positions follow the UVs"
                );
            }
        }
    }
}
