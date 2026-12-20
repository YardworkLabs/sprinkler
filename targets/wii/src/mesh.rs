use std::borrow::Cow;

use ember_mesh3d::cache::Vertex;
use ember_mesh3d::subdivide::subdivide;

const STEP: f32 = 0.5;
const BUDGET: usize = 8192;
const DRAW_TRIANGLES: u8 = 0x91;
const MAX_DRAW: usize = 65535;

pub fn triangles<'a>(
    vertices: &'a [Vertex],
    indices: Option<&[u16]>,
    skinned: bool,
) -> Option<(Cow<'a, [Vertex]>, Vec<u8>)> {
    if !skinned && let Some((vertices, indices)) = subdivide(vertices, indices, STEP, BUDGET) {
        return Some((Cow::Owned(vertices), display_list(&indices)));
    }
    let list = match indices {
        Some(indices) => display_list(&indices[..indices.len() / 3 * 3]),
        None => {
            let count = vertices.len() / 3 * 3;
            if count > 1 << 16 {
                return None;
            }
            display_list(&(0..count).map(|i| i as u16).collect::<Vec<_>>())
        }
    };
    Some((Cow::Borrowed(vertices), list))
}

pub fn display_list(indices: &[u16]) -> Vec<u8> {
    let mut list = Vec::with_capacity(
        (indices.len() * 8 + indices.len().div_ceil(MAX_DRAW) * 3).next_multiple_of(32),
    );
    for draw in indices.chunks(MAX_DRAW) {
        list.push(DRAW_TRIANGLES);
        list.extend((draw.len() as u16).to_be_bytes());
        for &i in draw {
            let [hi, lo] = i.to_be_bytes();
            list.extend([hi, lo, hi, lo, hi, lo, hi, lo]);
        }
    }
    list.resize(list.len().next_multiple_of(32), 0);
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vertex(x: f32, y: f32) -> Vertex {
        Vertex {
            position: [x, y, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0, 0.0],
            color: [255; 4],
        }
    }

    #[test]
    fn a_display_list_draws_triangles_by_one_index_per_vertex() {
        let list = display_list(&[0, 1, 0x0102]);
        assert_eq!(list.len(), 32);
        assert_eq!(list[..3], [0x91, 0, 3]);
        assert_eq!(
            list[3..27],
            [
                0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1, 1, 2, 1, 2, 1, 2, 1, 2
            ]
        );
        assert!(
            list[27..].iter().all(|&b| b == 0),
            "no-ops to the end of the line"
        );
        assert!(display_list(&[]).is_empty());
        let long = display_list(&vec![7; 65538]);
        assert_eq!(long[..3], [0x91, 0xff, 0xff]);
        assert_eq!(long[3 + 65535 * 8..][..3], [0x91, 0, 3]);
        assert_eq!(long.len() % 32, 0);
    }

    #[test]
    fn large_triangles_are_cut_and_small_or_skinned_meshes_kept() {
        let big = [vertex(0.0, 0.0), vertex(2.0, 0.0), vertex(0.0, 2.0)];
        let (vertices, list) = triangles(&big, None, false).unwrap();
        assert_eq!(
            (vertices.len(), list[..3].to_vec()),
            (28, vec![0x91, 0, 108])
        );
        let (vertices, list) = triangles(&big, Some(&[0, 1, 2]), true).unwrap();
        assert!(matches!(vertices, Cow::Borrowed(_)));
        assert_eq!(list[..3], [0x91, 0, 3]);
        let small = big.map(|v| Vertex {
            position: v.position.map(|c| c / 8.0),
            ..v
        });
        let (vertices, list) = triangles(&small, None, false).unwrap();
        assert_eq!((vertices.len(), list[..3].to_vec()), (3, vec![0x91, 0, 3]));
        assert!(
            triangles(&vec![small[0]; 65539], None, true).is_none(),
            "past 16-bit indices"
        );
    }
}
