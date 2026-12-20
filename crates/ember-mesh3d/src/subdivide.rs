use ember_gfx::{Vec2, Vec3};

use crate::cache::Vertex;

const MAX_VERTICES: usize = 1 << 16;
const MAX_CUTS: f32 = 512.0;

pub fn subdivide(
    vertices: &[Vertex],
    indices: Option<&[u16]>,
    step: f32,
    budget: usize,
) -> Option<(Vec<Vertex>, Vec<u16>)> {
    let count = indices.map_or(vertices.len(), <[u16]>::len) / 3;
    let corners = |t: usize| match indices {
        Some(indices) => [indices[3 * t], indices[3 * t + 1], indices[3 * t + 2]].map(usize::from),
        None => [3 * t, 3 * t + 1, 3 * t + 2],
    };
    if count == 0
        || !(step.is_finite() && step > 0.0)
        || (0..count).any(|t| corners(t).into_iter().any(|i| i >= vertices.len()))
    {
        return None;
    }
    let position = |i: usize| Vec3::from(vertices[i].position);
    let longest = (0..count)
        .map(corners)
        .flat_map(|[a, b, c]| [(a, b), (b, c), (c, a)])
        .map(|(a, b)| position(a).distance(position(b)))
        .fold(0.0, f32::max);
    let room = (budget as f32 / count as f32).sqrt().floor();
    let cuts = (longest / step).ceil().min(room).min(MAX_CUTS);
    if cuts.is_nan() || cuts < 2.0 {
        return None;
    }
    let n = cuts as usize;
    let per_triangle = (n + 1) * (n + 2) / 2;
    if count
        .checked_mul(per_triangle)
        .is_none_or(|total| total > MAX_VERTICES)
    {
        return None;
    }
    let mut out_vertices = Vec::with_capacity(count * per_triangle);
    let mut out_indices = Vec::with_capacity(count * n * n * 3);
    for t in 0..count {
        let corners = corners(t);
        let base = out_vertices.len();
        for i in 0..=n {
            for j in 0..=n - i {
                out_vertices.push(blend(vertices, corners, [n - i - j, i, j], n));
            }
        }
        let at = |i: usize, j: usize| {
            u16::try_from(base + i * (n + 1) - i * i.saturating_sub(1) / 2 + j)
                .expect("at most 1 << 16 vertices")
        };
        for i in 0..n {
            for j in 0..n - i {
                out_indices.extend([at(i, j), at(i + 1, j), at(i, j + 1)]);
                if j + 1 < n - i {
                    out_indices.extend([at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)]);
                }
            }
        }
    }
    Some((out_vertices, out_indices))
}

fn blend(vertices: &[Vertex], corners: [usize; 3], steps: [usize; 3], n: usize) -> Vertex {
    let mut terms: [(usize, f32); 3] =
        std::array::from_fn(|k| (corners[k], steps[k] as f32 / n as f32));
    terms.sort_unstable_by_key(|&(i, _)| i);
    let (mut position, mut normal, mut uv, mut color) =
        (Vec3::ZERO, Vec3::ZERO, Vec2::ZERO, [0.0f32; 4]);
    for (i, w) in terms {
        let v = &vertices[i];
        position += Vec3::from(v.position) * w;
        normal += Vec3::from(v.normal) * w;
        uv += Vec2::from(v.uv) * w;
        for (c, &byte) in color.iter_mut().zip(&v.color) {
            *c += f32::from(byte) * w;
        }
    }
    Vertex {
        position: position.to_array(),
        normal: normal.normalize_or(Vec3::Y).to_array(),
        uv: uv.to_array(),
        color: color.map(|c| c.round() as u8),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn vertex(x: f32, y: f32, color: u8) -> Vertex {
        Vertex {
            position: [x, y, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [x / 4.0, y / 4.0],
            color: [color, 0, 0, 255],
        }
    }

    fn square() -> (Vec<Vertex>, Vec<u16>) {
        (
            vec![
                vertex(0.0, 0.0, 0),
                vertex(4.0, 0.0, 100),
                vertex(0.0, 4.0, 200),
                vertex(4.0, 4.0, 50),
            ],
            vec![0, 1, 2, 1, 3, 2],
        )
    }

    fn area(v: &[Vertex], t: &[u16]) -> f32 {
        let p = |k: usize| Vec3::from(v[usize::from(t[k])].position);
        (p(1) - p(0)).cross(p(2) - p(0)).z / 2.0
    }

    #[test]
    fn large_triangles_are_cut_down_to_the_step_keeping_their_winding_and_attributes() {
        let (vertices, indices) = square();
        let (v, i) = subdivide(&vertices, Some(&indices), 1.5, 4096).unwrap();
        assert_eq!((v.len(), i.len()), (2 * 15, 2 * 16 * 3));
        assert!(
            i.as_chunks::<3>()
                .0
                .iter()
                .all(|t| (area(&v, t) - 0.5).abs() < 1e-5),
            "every triangle counter-clockwise, 1/16 of the half square"
        );
        let middle = v.iter().find(|v| v.position == [1.0, 1.0, 0.0]).unwrap();
        assert_eq!(
            (middle.uv, middle.color, middle.normal),
            ([0.25, 0.25], [75, 0, 0, 255], [0.0, 0.0, 1.0])
        );
        let edge = |t: &[Vertex]| {
            t.iter()
                .filter(|v| (v.position[0] + v.position[1] - 4.0).abs() < 1e-6)
                .map(|v| v.position.map(f32::to_bits))
                .collect::<HashSet<_>>()
        };
        assert_eq!(
            edge(&v[..15]),
            edge(&v[15..]),
            "the shared edge's points are the same bits"
        );
        assert_eq!(edge(&v[..15]).len(), 5);
    }

    #[test]
    fn the_budget_caps_the_cut_and_small_meshes_stay_as_they_are() {
        let (vertices, indices) = square();
        let (v, i) = subdivide(&vertices, None, 0.1, 9).unwrap();
        assert_eq!(
            (v.len(), i.len()),
            (10, 9 * 3),
            "the first triangle only, in vertex order, n = 3"
        );
        assert!(
            subdivide(&vertices, Some(&indices), 6.0, 4096).is_none(),
            "no edge longer than the step"
        );
        assert!(
            subdivide(&vertices, Some(&indices), 0.1, 7).is_none(),
            "the budget leaves n at 1"
        );
        assert!(subdivide(&vertices, Some(&[]), 0.1, 4096).is_none());
        let many = [0u16, 1, 2].repeat(2000);
        assert!(
            subdivide(&vertices, Some(&many), 0.1, 1 << 20).is_none(),
            "past 16-bit indices"
        );
    }

    #[test]
    fn bad_input_is_left_as_it_is() {
        let (vertices, indices) = square();
        assert!(
            subdivide(&vertices, Some(&[0, 1, 4]), 0.1, 4096).is_none(),
            "an index past the vertices"
        );
        assert!(subdivide(&vertices, Some(&[0, 1, u16::MAX]), 0.1, 4096).is_none());
        assert!(
            subdivide(&vertices[..2], None, 0.1, 4096).is_none(),
            "no whole triangle"
        );
        for step in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!(
                subdivide(&vertices, Some(&indices), step, usize::MAX).is_none(),
                "step {step}"
            );
        }
        let far = [
            vertex(0.0, 0.0, 0),
            Vertex {
                position: [f32::MAX, 0.0, 0.0],
                ..vertex(0.0, 0.0, 0)
            },
            vertex(0.0, 4.0, 0),
        ];
        assert!(
            subdivide(&far, None, f32::MIN_POSITIVE, usize::MAX).is_none(),
            "an endless cut is past 16-bit indices"
        );
        let (v, i) = subdivide(&far, None, f32::MIN_POSITIVE, 1 << 16).unwrap();
        assert_eq!(
            (v.len(), i.len()),
            (257 * 258 / 2, 256 * 256 * 3),
            "the budget caps it"
        );
        assert_eq!(i.iter().copied().max(), Some((v.len() - 1) as u16));
        let nan = [
            Vertex {
                position: [f32::NAN; 3],
                ..vertex(0.0, 0.0, 0)
            },
            vertex(4.0, 0.0, 0),
            vertex(0.0, 4.0, 0),
        ];
        assert!(
            subdivide(&nan, None, 1.5, 4096).is_some_and(|(v, _)| v.len() == 15),
            "a broken position does not stop the others"
        );
    }
}
