use ember_core::ember_gfx::{Aabb, Mat4, Vec2, Vec3, Vec4};
use ember_mesh3d::scene::Cull;

use crate::sys::MeshVertex;

const HALF: Vec2 = Vec2::new(
    crate::WINDOW_WIDTH as f32 / 2.0,
    crate::WINDOW_HEIGHT as f32 / 2.0,
);
const GUARD: f32 = 8.0;
pub const MAX_EDGE: f32 = 32.0;
const MAX_DEPTH: u32 = 12;
const MARGIN: f32 = 1.0 + 1.0 / 64.0;
const NEW: u32 = u32::MAX;

const NEAR: u8 = 1;
const LEFT: u8 = 2;
const RIGHT: u8 = 4;
const BOTTOM: u8 = 8;
const TOP: u8 = 16;

pub fn needs_cpu(clip: &Mat4, bounds: &Aabb, triangles: usize, lit: bool) -> bool {
    if bounds.is_empty() {
        return true;
    }
    let (mut lo, mut hi) = (Vec2::MAX, Vec2::MIN);
    for i in 0..8 {
        let pick = |bit: u32, min: f32, max: f32| if i & bit != 0 { max } else { min };
        let corner = Vec3::new(
            pick(1, bounds.min.x, bounds.max.x),
            pick(2, bounds.min.y, bounds.max.y),
            pick(4, bounds.min.z, bounds.max.z),
        );
        let c = *clip * corner.extend(1.0);
        if !c.is_finite()
            || c.w <= 0.0
            || c.z < 0.0
            || c.x.abs() > GUARD * c.w
            || c.y.abs() > GUARD * c.w
        {
            return true;
        }
        let p = Vec2::new(c.x, c.y) / c.w;
        (lo, hi) = (lo.min(p), hi.max(p));
    }
    let size = (hi.min(Vec2::ONE) - lo.max(Vec2::NEG_ONE)).max(Vec2::ZERO) * HALF;
    lit && size.x * size.y > triangles as f32 * MAX_EDGE * MAX_EDGE / 2.0
}

fn mix(a: &MeshVertex, b: &MeshVertex, t: f32) -> MeshVertex {
    let mix = |a: f32, b: f32| a + (b - a) * t;
    let color = if a.color == b.color {
        a.color
    } else {
        (0..4).fold(0, |c, i| {
            let (x, y) = ((a.color >> (8 * i)) & 0xff, (b.color >> (8 * i)) & 0xff);
            c | ((mix(x as f32, y as f32) + 0.5) as u32) << (8 * i)
        })
    };
    MeshVertex {
        uv: [mix(a.uv[0], b.uv[0]), mix(a.uv[1], b.uv[1])],
        color,
        normal: [
            mix(a.normal[0], b.normal[0]),
            mix(a.normal[1], b.normal[1]),
            mix(a.normal[2], b.normal[2]),
        ],
        position: [
            mix(a.position[0], b.position[0]),
            mix(a.position[1], b.position[1]),
            mix(a.position[2], b.position[2]),
        ],
    }
}

#[derive(Clone, Copy, Default)]
struct Corner {
    clip: Vec4,
    vertex: MeshVertex,
    source: u32,
}

impl Corner {
    fn lerp(&self, other: &Corner, t: f32) -> Corner {
        Corner {
            clip: self.clip.lerp(other.clip, t),
            vertex: mix(&self.vertex, &other.vertex, t),
            source: NEW,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Point {
    screen: Vec2,
    w: f32,
}

impl Point {
    fn new(clip: Vec4) -> Point {
        Point {
            screen: Vec2::new(clip.x, clip.y) / clip.w * HALF,
            w: clip.w,
        }
    }
}

fn outcode(c: Vec4) -> u8 {
    let w = c.w * MARGIN;
    let mut code = 0;
    for (outside, plane) in [
        (c.z < 0.0, NEAR),
        (c.x < -w, LEFT),
        (c.x > w, RIGHT),
        (c.y < -w, BOTTOM),
        (c.y > w, TOP),
    ] {
        if outside {
            code |= plane;
        }
    }
    code
}

fn distance(c: Vec4, plane: u8) -> f32 {
    let w = c.w * MARGIN;
    match plane {
        NEAR => c.z,
        LEFT => c.x + w,
        RIGHT => w - c.x,
        BOTTOM => c.y + w,
        _ => w - c.y,
    }
}

#[derive(Clone, Copy, Default)]
struct Polygon {
    corners: [Corner; 8],
    len: usize,
}

impl Polygon {
    fn clipped(&self, plane: u8) -> Polygon {
        let mut out = Polygon::default();
        for i in 0..self.len {
            let (a, b) = (&self.corners[i], &self.corners[(i + 1) % self.len]);
            let (da, db) = (distance(a.clip, plane), distance(b.clip, plane));
            if da >= 0.0 {
                out.push(*a);
            }
            if (da >= 0.0) != (db >= 0.0) {
                let (a, b, da, db) = if b.source < a.source {
                    (b, a, db, da)
                } else {
                    (a, b, da, db)
                };
                out.push(a.lerp(b, da / (da - db)));
            }
        }
        out
    }

    fn push(&mut self, corner: Corner) {
        if self.len < self.corners.len() {
            self.corners[self.len] = corner;
            self.len += 1;
        }
    }
}

pub struct Cut<'a> {
    pub vertices: &'a [MeshVertex],
    pub indices: &'a [u16],
}

#[derive(Default)]
pub struct Clipper {
    clip: Vec<Vec4>,
    remap: Vec<u32>,
    vertices: Vec<MeshVertex>,
    points: Vec<Point>,
    indices: Vec<u16>,
    stack: Vec<([u16; 3], u32)>,
}

impl Clipper {
    pub fn triangles(
        &mut self,
        vertices: &[MeshVertex],
        indices: Option<&[u16]>,
        clip: Mat4,
        cull: Cull,
        halve: bool,
        limit: usize,
    ) -> Option<Cut<'_>> {
        self.vertices.clear();
        self.points.clear();
        self.indices.clear();
        self.clip.clear();
        self.clip.extend(
            vertices
                .iter()
                .map(|v| clip * Vec3::from(v.position).extend(1.0)),
        );
        self.remap.clear();
        self.remap.resize(vertices.len(), NEW);
        let count = indices.map_or(vertices.len(), <[u16]>::len) / 3;
        for t in 0..count {
            let source = |k: usize| indices.map_or(3 * t + k, |i| usize::from(i[3 * t + k]));
            let corners = [source(0), source(1), source(2)];
            let codes = corners.map(|i| outcode(self.clip[i]));
            if codes[0] & codes[1] & codes[2] != 0 {
                continue;
            }
            let mut polygon = Polygon {
                len: 3,
                ..Default::default()
            };
            for (corner, &i) in polygon.corners.iter_mut().zip(&corners) {
                *corner = Corner {
                    clip: self.clip[i],
                    vertex: vertices[i],
                    source: i as u32,
                };
            }
            for plane in [NEAR, LEFT, RIGHT, BOTTOM, TOP] {
                if (codes[0] | codes[1] | codes[2]) & plane != 0 {
                    polygon = polygon.clipped(plane);
                }
            }
            if polygon.len < 3 {
                continue;
            }
            let n = polygon.len;
            let points: [Point; 8] = std::array::from_fn(|i| {
                if i < n {
                    Point::new(polygon.corners[i].clip)
                } else {
                    Point::default()
                }
            });
            let area: f32 = (0..n)
                .map(|i| points[i].screen.perp_dot(points[(i + 1) % n].screen))
                .sum();
            let kept = match cull {
                Cull::Back => area > 0.0,
                Cull::Front => area < 0.0,
                Cull::None => area != 0.0,
            };
            if !kept {
                continue;
            }
            let mut fan = [0u16; 8];
            for i in 0..n {
                fan[i] = self.corner(&polygon.corners[i], points[i], limit)?;
            }
            for i in 1..n - 1 {
                self.emit([fan[0], fan[i], fan[i + 1]], halve, limit)?;
            }
        }
        Some(Cut {
            vertices: &self.vertices,
            indices: &self.indices,
        })
    }

    fn corner(&mut self, c: &Corner, point: Point, limit: usize) -> Option<u16> {
        if c.source != NEW && self.remap[c.source as usize] != NEW {
            return Some(self.remap[c.source as usize] as u16);
        }
        let i = self.push(c.vertex, point, limit)?;
        if c.source != NEW {
            self.remap[c.source as usize] = u32::from(i);
        }
        Some(i)
    }

    fn push(&mut self, vertex: MeshVertex, point: Point, limit: usize) -> Option<u16> {
        let i = u16::try_from(self.vertices.len()).ok()?;
        if self.bytes() + size_of::<MeshVertex>() > limit {
            return None;
        }
        self.vertices.push(vertex);
        self.points.push(point);
        Some(i)
    }

    fn bytes(&self) -> usize {
        self.vertices.len() * size_of::<MeshVertex>() + self.indices.len() * size_of::<u16>()
    }

    fn emit(&mut self, triangle: [u16; 3], halve: bool, limit: usize) -> Option<()> {
        self.stack.push((triangle, 0));
        while let Some((t, depth)) = self.stack.pop() {
            if halve && depth < MAX_DEPTH {
                let s = t.map(|i| self.points[usize::from(i)].screen);
                let edges = [
                    s[0].distance_squared(s[1]),
                    s[1].distance_squared(s[2]),
                    s[2].distance_squared(s[0]),
                ];
                let a = if edges[0] >= edges[1] && edges[0] >= edges[2] {
                    0
                } else if edges[1] >= edges[2] {
                    1
                } else {
                    2
                };
                if edges[a] > MAX_EDGE * MAX_EDGE {
                    let (b, c) = ((a + 1) % 3, (a + 2) % 3);
                    let middle = match self.middle(t[a], t[b], limit) {
                        Some(m) => m,
                        None => {
                            self.stack.clear();
                            return None;
                        }
                    };
                    self.stack.push(([t[a], middle, t[c]], depth + 1));
                    self.stack.push(([middle, t[b], t[c]], depth + 1));
                    continue;
                }
            }
            if self.bytes() + 3 * size_of::<u16>() > limit {
                self.stack.clear();
                return None;
            }
            self.indices.extend(t);
        }
        Some(())
    }

    fn middle(&mut self, a: u16, b: u16, limit: usize) -> Option<u16> {
        let (a, b) = (usize::from(a.min(b)), usize::from(a.max(b)));
        let (pa, pb) = (self.points[a], self.points[b]);
        let t = pa.w / (pa.w + pb.w);
        let vertex = mix(&self.vertices[a], &self.vertices[b], t);
        self.push(
            vertex,
            Point {
                screen: (pa.screen + pb.screen) / 2.0,
                w: pa.w + (pb.w - pa.w) * t,
            },
            limit,
        )
    }
}

#[cfg(test)]
mod tests {
    use ember_core::ember_gfx::Projection;

    use super::*;

    fn vertex(x: f32, y: f32, z: f32) -> MeshVertex {
        MeshVertex {
            uv: [x, z],
            color: 0xff00_00ff,
            normal: [0.0, 1.0, 0.0],
            position: [x, y, z],
        }
    }

    fn clip() -> Mat4 {
        Projection::Perspective {
            fov_y: 1.0,
            near: 0.1,
            far: 100.0,
        }
        .matrix(480.0 / 272.0)
            * Mat4::from_translation(Vec3::NEG_Y)
    }

    fn floor(size: f32) -> Vec<MeshVertex> {
        let [a, b, c, d] = [
            vertex(-size, 0.0, size),
            vertex(size, 0.0, size),
            vertex(size, 0.0, -size),
            vertex(-size, 0.0, -size),
        ];
        vec![a, b, c, a, c, d]
    }

    fn on_screen(clip: Mat4, v: &MeshVertex) -> bool {
        let c = clip * Vec3::from(v.position).extend(1.0);
        c.z >= -1e-4 && c.x.abs() <= c.w * MARGIN + 1e-3 && c.y.abs() <= c.w * MARGIN + 1e-3
    }

    fn triangles(cut: &Cut) -> Vec<MeshVertex> {
        cut.indices
            .iter()
            .map(|&i| cut.vertices[usize::from(i)])
            .collect()
    }

    #[test]
    fn a_floor_reaching_behind_the_camera_is_clipped_to_the_screen() {
        let floor = floor(15.0);
        let bounds = Aabb::from_points(floor.iter().map(|v| Vec3::from(v.position)));
        assert!(needs_cpu(&clip(), &bounds, 2, false));
        let mut clipper = Clipper::default();
        let cut = clipper
            .triangles(&floor, None, clip(), Cull::Back, false, 10_000)
            .unwrap();
        assert!(!cut.indices.is_empty() && cut.indices.len().is_multiple_of(3));
        assert!(
            cut.vertices.iter().all(|v| on_screen(clip(), v)),
            "everything is in front and on the screen"
        );
        assert!(
            cut.vertices.iter().all(|v| v.position[1] == 0.0
                && v.color == 0xff00_00ff
                && v.uv == [v.position[0], v.position[2]]),
            "interpolated on the floor"
        );
        assert!(
            clipper
                .triangles(&floor, None, clip(), Cull::Front, false, 10_000)
                .unwrap()
                .indices
                .is_empty(),
            "seen from above"
        );
    }

    #[test]
    fn lit_triangles_are_halved_until_small_on_screen() {
        let floor = floor(15.0);
        let mut clipper = Clipper::default();
        let cut = clipper
            .triangles(&floor, None, clip(), Cull::None, true, 100_000)
            .unwrap();
        let out = triangles(&cut);
        for t in out.chunks(3) {
            let s: Vec<Vec2> = t
                .iter()
                .map(|v| {
                    let c = clip() * Vec3::from(v.position).extend(1.0);
                    Vec2::new(c.x, c.y) / c.w * HALF
                })
                .collect();
            let longest = s[0]
                .distance(s[1])
                .max(s[1].distance(s[2]))
                .max(s[2].distance(s[0]));
            assert!(longest <= MAX_EDGE + 1e-3, "{longest}");
        }
        assert!(out.len() / 3 < 1500, "{} triangles", out.len() / 3);
        assert!(
            cut.vertices.len() < cut.indices.len() / 2,
            "{} vertices for {} triangles: a halving adds one",
            cut.vertices.len(),
            out.len() / 3
        );
        assert!(
            clipper
                .triangles(&floor, None, clip(), Cull::None, true, 4_000)
                .is_none(),
            "over the limit"
        );
    }

    #[test]
    fn small_draws_in_view_go_to_the_ge_as_they_are() {
        let ahead = Mat4::from_translation(Vec3::new(0.0, 1.0, -5.0));
        let bounds = Aabb {
            min: Vec3::NEG_ONE,
            max: Vec3::ONE,
        };
        assert!(
            !needs_cpu(&(clip() * ahead), &bounds, 960, true),
            "a finely cut sphere"
        );
        assert!(
            needs_cpu(&(clip() * ahead), &bounds, 12, true),
            "a lit cube is cut finer"
        );
        assert!(
            !needs_cpu(&(clip() * ahead), &bounds, 12, false),
            "unless unlit"
        );
        let far_off = Mat4::from_translation(Vec3::new(60.0, 1.0, -5.0));
        assert!(
            needs_cpu(&(clip() * far_off), &bounds, 12, false),
            "past the drawing area"
        );
        let broken = Mat4::from_translation(Vec3::new(f32::NAN, 0.0, -5.0));
        assert!(
            needs_cpu(&(clip() * broken), &bounds, 12, false),
            "a non-finite corner"
        );
        let flipped = Mat4::from_cols(Vec4::X, Vec4::Y, Vec4::Z, Vec4::new(0.0, 0.0, 0.5, -1.0));
        assert!(
            needs_cpu(&flipped, &bounds, 12, false),
            "w at or below zero"
        );
    }

    #[test]
    fn triangles_off_screen_are_dropped_and_indices_are_followed() {
        let vertices = [
            vertex(-1.0, 1.0, -5.0),
            vertex(1.0, 1.0, -5.0),
            vertex(0.0, 2.0, -5.0),
            vertex(0.0, 1.0, 5.0),
        ];
        let mut clipper = Clipper::default();
        let cut = clipper
            .triangles(
                &vertices,
                Some(&[0, 1, 2, 3, 3, 3, 0, 2, 1]),
                clip(),
                Cull::None,
                false,
                1000,
            )
            .unwrap();
        assert_eq!(
            cut.vertices,
            &vertices[..3],
            "whole triangles share their vertices; the one behind the camera goes"
        );
        assert_eq!(cut.indices, [0, 1, 2, 0, 2, 1]);
    }
}
