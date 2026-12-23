use std::ops::{Range, RangeInclusive};
use std::sync::LazyLock;

use ember_core::Vec2;
use ember_core::ember_gfx::{CompressedPayload, TextureData, TextureFormat, rgba8_byte_len};

use crate::draw::Quad;

pub fn drawable(data: &TextureData) -> bool {
    data.array_layers.is_none()
        && data.width > 0
        && data.height > 0
        && (matches!(
            data.compressed.as_deref(),
            Some(CompressedPayload::Native(_))
        ) || rgba8(data))
}

pub fn rgba8(data: &TextureData) -> bool {
    !data.is_compressed() && rgba8_byte_len(data.width, data.height, 1) == Some(data.pixels.len())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub width: u32,
    pub height: u32,
    pub image_width: u32,
    pub image_height: u32,
}

impl Layout {
    pub fn for_image(width: u32, height: u32, sides: RangeInclusive<u32>) -> Self {
        let largest = (*sides.end()).clamp(1, 1 << 31);
        let (image_width, image_height) = (width.clamp(1, largest), height.clamp(1, largest));
        let side = |n: u32| n.next_power_of_two().max(*sides.start());
        Self {
            width: side(image_width),
            height: side(image_height),
            image_width,
            image_height,
        }
    }

    pub fn texels(&self) -> usize {
        self.width as usize * self.height as usize
    }

    pub fn byte_len(&self) -> usize {
        self.texels() * 4
    }

    pub fn uv(&self, u: f32, v: f32) -> (f32, f32) {
        let ratio = |image: u32, side: u32| {
            if side == 0 {
                0.0
            } else {
                image as f32 / side as f32
            }
        };
        (
            u * ratio(self.image_width, self.width),
            v * ratio(self.image_height, self.height),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tiles {
    pub width: u32,
    pub height: u32,
    pub tile_width: u32,
    pub tile_height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    tile: u32,
    s: [f32; 2],
    uv: [f32; 2],
}

impl Tiles {
    pub fn columns(&self) -> u32 {
        self.width.div_ceil(self.tile_width)
    }

    pub fn rows(&self) -> u32 {
        self.height.div_ceil(self.tile_height)
    }

    pub fn layout(&self) -> Layout {
        Layout {
            width: self.tile_width,
            height: self.tile_height,
            image_width: self.tile_width,
            image_height: self.tile_height,
        }
    }

    pub fn holding(&self, [u0, v0, u1, v1]: [f32; 4]) -> Option<(u32, [f32; 4])> {
        let one = |from: f32, to: f32, side: u32, count: u32| {
            let mut spans = spans(from, to, side, count);
            let tile = spans.next()?.tile;
            spans.next().is_none().then_some(tile)
        };
        let (w, h) = (self.width as f32, self.height as f32);
        let column = one(u0 * w, u1 * w, self.tile_width, self.columns())?;
        let row = one(v0 * h, v1 * h, self.tile_height, self.rows())?;
        let tile = row * self.columns() + column;
        Some((tile, self.map(tile)))
    }

    pub fn map(&self, tile: u32) -> [f32; 4] {
        let (column, row) = (tile % self.columns().max(1), tile / self.columns().max(1));
        [
            self.width as f32 / self.tile_width as f32,
            self.height as f32 / self.tile_height as f32,
            -(column as f32),
            -(row as f32),
        ]
    }

    pub fn split(&self, quad: &Quad, out: &mut Vec<(u32, Quad)>) {
        let [u0, v0, u1, v1] = quad.uv;
        let (sin, cos) = quad.angle.sin_cos();
        let (w, h) = (self.width as f32, self.height as f32);
        for row in spans(v0 * h, v1 * h, self.tile_height, self.rows()) {
            for column in spans(u0 * w, u1 * w, self.tile_width, self.columns()) {
                let ([s0, s1], [t0, t1]) = (column.s, row.s);
                let x = ((s0 + s1) * 0.5 - 0.5) * quad.size.x;
                let y = ((t0 + t1) * 0.5 - 0.5) * quad.size.y;
                let colors = if quad.colors.iter().all(|&c| c == quad.colors[0]) {
                    quad.colors
                } else {
                    [(s0, t0), (s1, t0), (s0, t1), (s1, t1)].map(|(s, t)| mix(quad.colors, s, t))
                };
                let piece = Quad {
                    center: Vec2::new(
                        quad.center.x + x * cos - y * sin,
                        quad.center.y + x * sin + y * cos,
                    ),
                    size: Vec2::new((s1 - s0) * quad.size.x, (t1 - t0) * quad.size.y),
                    uv: [column.uv[0], row.uv[0], column.uv[1], row.uv[1]],
                    colors,
                    ..*quad
                };
                out.push((row.tile * self.columns() + column.tile, piece));
            }
        }
    }
}

fn spans(from: f32, to: f32, side: u32, count: u32) -> impl Iterator<Item = Span> {
    let snap = |p: f32| {
        if (p - p.round()).abs() < 1e-3 {
            p.round()
        } else {
            p
        }
    };
    let (from, to) = (snap(from), snap(to));
    let (low, high) = (from.min(to), from.max(to));
    let side_f = side as f32;
    let last_tile = count.saturating_sub(1) as f32;
    let first = (low / side_f).floor().clamp(0.0, last_tile) as u32;
    let last = ((high / side_f).ceil() - 1.0).clamp(first as f32, last_tile) as u32;
    let along = move |p: f32| {
        if to == from {
            0.0
        } else {
            (p - from) / (to - from)
        }
    };
    (first..=last).map(move |tile| {
        let origin = (tile * side) as f32;
        let a = if tile == first { low } else { origin };
        let b = if tile == last { high } else { origin + side_f };
        let (start, end) = if to < from { (b, a) } else { (a, b) };
        let s = if to == from {
            [0.0, 1.0]
        } else {
            [along(start), along(end)]
        };
        Span {
            tile,
            s,
            uv: [(start - origin) / side_f, (end - origin) / side_f],
        }
    })
}

fn mix(colors: [u32; 4], s: f32, t: f32) -> u32 {
    (0..4).fold(0, |out, i| {
        let channel = |c: u32| ((c >> (i * 8)) & 0xff) as f32;
        let top = channel(colors[0]) + (channel(colors[1]) - channel(colors[0])) * s;
        let bottom = channel(colors[2]) + (channel(colors[3]) - channel(colors[2])) * s;
        out | ((top + (bottom - top) * t).round() as u32) << (i * 8)
    })
}

pub fn srgb_encode(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else if c == 1.0 {
        1.0
    } else {
        1.055 * c.max(0.0).powf(1.0 / 2.4) - 0.055
    }
}

static SRGB_ENCODE: LazyLock<[u8; 256]> =
    LazyLock::new(|| std::array::from_fn(|i| (srgb_encode(i as f32 / 255.0) * 255.0 + 0.5) as u8));

pub fn image_texels(data: &TextureData, layout: Layout, put: impl FnMut(u32, u32, [u8; 4])) {
    image_rows(data, layout, 0..layout.height, put);
}

pub fn image_rows(
    data: &TextureData,
    layout: Layout,
    rows: Range<u32>,
    mut put: impl FnMut(u32, u32, [u8; 4]),
) {
    let readable = rgba8_byte_len(data.width, data.height, 1)
        .is_some_and(|len| len > 0 && len <= data.pixels.len());
    if !readable || layout.image_width == 0 || layout.image_height == 0 {
        return;
    }
    let encode = (data.format == TextureFormat::Rgba8Unorm).then(|| &*SRGB_ENCODE);
    let source = |at: u32, image: u32, data: u32| {
        (u64::from(at.min(image - 1)) * u64::from(data) / u64::from(image)) as usize
    };
    let columns: Vec<usize> = (0..layout.width)
        .map(|x| source(x, layout.image_width, data.width) * 4)
        .collect();
    for row in rows {
        let source_row = source(row, layout.image_height, data.height);
        let line = &data.pixels[source_row * data.width as usize * 4..][..data.width as usize * 4];
        for (x, &column) in (0..).zip(&columns) {
            let [r, g, b, a] = line[column..column + 4] else {
                unreachable!()
            };
            let (r, g, b) = match encode {
                Some(lut) => (lut[r as usize], lut[g as usize], lut[b as usize]),
                None => (r, g, b),
            };
            put(x, row, [r, g, b, a]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u32, height: u32, texel: impl Fn(u32, u32) -> [u8; 4]) -> TextureData {
        let texel = &texel;
        let pixels = (0..height)
            .flat_map(|y| (0..width).flat_map(move |x| texel(x, y)))
            .collect();
        TextureData {
            width,
            height,
            pixels,
            ..Default::default()
        }
    }

    fn texels(data: &TextureData, layout: Layout) -> Vec<Vec<[u8; 4]>> {
        let mut out = vec![vec![[0; 4]; layout.width as usize]; layout.height as usize];
        image_texels(data, layout, |x, row, rgba| {
            out[row as usize][x as usize] = rgba
        });
        out
    }

    #[test]
    fn images_get_power_of_two_textures_in_the_sides_range() {
        assert_eq!(
            Layout::for_image(30, 3, 8..=1024),
            Layout {
                width: 32,
                height: 8,
                image_width: 30,
                image_height: 3
            }
        );
        assert_eq!(Layout::for_image(64, 64, 8..=1024).byte_len(), 64 * 64 * 4);
        assert_eq!(
            Layout::for_image(4000, 1, 8..=1024),
            Layout {
                width: 1024,
                height: 8,
                image_width: 1024,
                image_height: 1
            }
        );
        assert_eq!(
            Layout::for_image(600, 3, 1..=512),
            Layout {
                width: 512,
                height: 4,
                image_width: 512,
                image_height: 3
            }
        );
        let layout = Layout::for_image(30, 20, 8..=1024);
        assert_eq!(layout.uv(0.0, 0.0), (0.0, 0.0));
        assert_eq!(layout.uv(1.0, 1.0), (30.0 / 32.0, 20.0 / 32.0));
    }

    #[test]
    fn padding_repeats_the_edge_texels() {
        let data = image(2, 2, |x, y| [x as u8 * 100, y as u8 * 100, 7, 255]);
        let out = texels(&data, Layout::for_image(2, 2, 8..=1024));
        assert_eq!(
            (out[0][0], out[0][1], out[1][0]),
            ([0, 0, 7, 255], [100, 0, 7, 255], [0, 100, 7, 255])
        );
        assert_eq!(out[1][5], out[1][1], "the right edge");
        assert_eq!(out[7][1], out[1][1], "the bottom edge");
    }

    #[test]
    fn linear_textures_are_encoded_and_large_ones_shrink() {
        let mut data = image(2048, 1, |x, _| [128, 0, 255, (x / 1024) as u8]);
        data.format = TextureFormat::Rgba8Unorm;
        let out = texels(&data, Layout::for_image(2048, 1, 8..=1024));
        assert_eq!(out[0][0], [188, 0, 255, 0]);
        assert_eq!(out[0][1023][3], 1, "column 1023 samples source column 2046");
    }

    const SHEET: Tiles = Tiles {
        width: 300,
        height: 200,
        tile_width: 128,
        tile_height: 128,
    };

    fn quad(center: Vec2, size: Vec2, angle: f32, uv: [f32; 4]) -> Quad {
        Quad::new(
            crate::draw::Source::Texture(1),
            center,
            size,
            angle,
            uv,
            crate::draw::WHITE,
        )
    }

    fn texel(rect: [f32; 4], tiles: Tiles) -> [f32; 4] {
        let [x0, y0, x1, y1] = rect;
        let (w, h) = (tiles.width as f32, tiles.height as f32);
        [x0 / w, y0 / h, x1 / w, y1 / h]
    }

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1e-4)
    }

    #[test]
    fn a_quad_inside_one_tile_keeps_its_place_with_uvs_in_that_tile() {
        let mut out = Vec::new();
        SHEET.split(
            &quad(
                Vec2::new(50.0, 60.0),
                Vec2::new(20.0, 10.0),
                0.3,
                texel([130.0, 10.0, 150.0, 20.0], SHEET),
            ),
            &mut out,
        );
        assert_eq!(out.len(), 1);
        let (tile, piece) = out[0];
        assert_eq!(
            (tile, piece.center, piece.size, piece.angle),
            (1, Vec2::new(50.0, 60.0), Vec2::new(20.0, 10.0), 0.3)
        );
        assert!(
            close(
                piece.uv,
                [2.0 / 128.0, 10.0 / 128.0, 22.0 / 128.0, 20.0 / 128.0]
            ),
            "{:?}",
            piece.uv
        );
        assert_eq!(
            SHEET.layout(),
            Layout {
                width: 128,
                height: 128,
                image_width: 128,
                image_height: 128
            }
        );
        assert_eq!((SHEET.columns(), SHEET.rows()), (3, 2));
    }

    #[test]
    fn a_quad_across_tile_edges_is_cut_there_into_pieces_that_cover_it() {
        let mut out = Vec::new();
        SHEET.split(
            &quad(
                Vec2::new(100.0, 100.0),
                Vec2::new(40.0, 20.0),
                0.0,
                texel([118.0, 120.0, 138.0, 130.0], SHEET),
            ),
            &mut out,
        );
        let tiles: Vec<u32> = out.iter().map(|(tile, _)| *tile).collect();
        assert_eq!(tiles, [0, 1, 3, 4]);
        let [(_, top_left), (_, top_right), (_, bottom_left), _] = out[..] else {
            unreachable!()
        };
        let place = |q: Quad| [q.center.x, q.center.y, q.size.x, q.size.y];
        assert!(
            close(place(top_left), [90.0, 98.0, 20.0, 16.0]),
            "{top_left:?}"
        );
        assert!(
            close(place(top_right), [110.0, 98.0, 20.0, 16.0]),
            "{top_right:?}"
        );
        assert!(
            close(place(bottom_left), [90.0, 108.0, 20.0, 4.0]),
            "{bottom_left:?}"
        );
        assert!(close(top_left.uv, [118.0 / 128.0, 120.0 / 128.0, 1.0, 1.0]));
        assert!(close(top_right.uv, [0.0, 120.0 / 128.0, 10.0 / 128.0, 1.0]));
        assert!(close(
            bottom_left.uv,
            [118.0 / 128.0, 0.0, 1.0, 2.0 / 128.0]
        ));
    }

    #[test]
    fn flipped_and_turned_quads_put_each_piece_where_its_texels_were() {
        let mut out = Vec::new();
        SHEET.split(
            &quad(
                Vec2::new(100.0, 100.0),
                Vec2::new(40.0, 10.0),
                0.0,
                texel([138.0, 0.0, 118.0, 5.0], SHEET),
            ),
            &mut out,
        );
        let [(0, right), (1, left)] = out[..] else {
            panic!("{out:?}")
        };
        assert_eq!((left.center.x, right.center.x), (90.0, 110.0));
        assert!(
            close(left.uv, [10.0 / 128.0, 0.0, 0.0, 5.0 / 128.0]),
            "{:?}",
            left.uv
        );
        out.clear();
        SHEET.split(
            &quad(
                Vec2::new(0.0, 0.0),
                Vec2::new(40.0, 10.0),
                std::f32::consts::FRAC_PI_2,
                texel([118.0, 0.0, 138.0, 5.0], SHEET),
            ),
            &mut out,
        );
        let (_, second) = out[1];
        assert!(
            (second.center.x).abs() < 1e-4 && (second.center.y - 10.0).abs() < 1e-4,
            "{:?}",
            second.center
        );
    }

    #[test]
    fn edges_on_tile_edges_reach_no_further_tile() {
        let mut out = Vec::new();
        for (width, from, to, tile) in [
            (563, 256.0, 384.0, 2),
            (563, 384.0, 256.0, 2),
            (388, 128.0, 256.0, 1),
        ] {
            let tiles = Tiles {
                width,
                height: 128,
                tile_width: 128,
                tile_height: 128,
            };
            out.clear();
            tiles.split(
                &quad(
                    Vec2::ZERO,
                    Vec2::new(128.0, 16.0),
                    0.0,
                    texel([from, 0.0, to, 16.0], tiles),
                ),
                &mut out,
            );
            assert_eq!(
                out.iter().map(|(tile, _)| *tile).collect::<Vec<_>>(),
                [tile],
                "{width}: {from} to {to}"
            );
            assert_eq!(out[0].1.size, Vec2::new(128.0, 16.0));
        }
    }

    #[test]
    fn pieces_blend_corner_colours_and_runs_past_the_edge_stay_in_the_edge_tile() {
        let mut out = Vec::new();
        let mut gradient = quad(
            Vec2::new(0.0, 0.0),
            Vec2::new(20.0, 10.0),
            0.0,
            texel([118.0, 0.0, 138.0, 5.0], SHEET),
        );
        gradient.colors = [0xff00_0000, 0xff00_00c8, 0xff00_0000, 0xff00_00c8];
        SHEET.split(&gradient, &mut out);
        assert_eq!(
            out[0].1.colors,
            [0xff00_0000, 0xff00_0064, 0xff00_0000, 0xff00_0064],
            "half way: 100 of 200"
        );
        out.clear();
        SHEET.split(
            &quad(
                Vec2::new(0.0, 0.0),
                Vec2::new(10.0, 10.0),
                0.0,
                [-0.1, 0.5, 1.1, 0.5],
            ),
            &mut out,
        );
        assert_eq!(
            out.iter().map(|(tile, _)| *tile).collect::<Vec<_>>(),
            [0, 1, 2],
            "a zero-height run is one row"
        );
        assert!(out[0].1.uv[0] < 0.0 && out[2].1.uv[2] > (300.0 - 256.0) / 128.0);
    }

    #[test]
    fn a_rectangle_inside_one_tile_maps_into_it_and_one_across_an_edge_has_no_tile() {
        let tiles = Tiles {
            width: 300,
            height: 200,
            tile_width: 128,
            tile_height: 128,
        };
        let uv =
            |x0: f32, y0: f32, x1: f32, y1: f32| [x0 / 300.0, y0 / 200.0, x1 / 300.0, y1 / 200.0];
        let (tile, [su, sv, ou, ov]) = tiles.holding(uv(128.0, 160.0, 160.0, 192.0)).unwrap();
        assert_eq!(tile, 4, "the second column of the second row");
        let at = |x: f32, y: f32| ((x / 300.0) * su + ou, (y / 200.0) * sv + ov);
        assert!(close(
            [
                at(128.0, 160.0).0,
                at(128.0, 160.0).1,
                at(160.0, 192.0).0,
                at(160.0, 192.0).1
            ],
            [0.0, 0.25, 0.25, 0.5]
        ));
        assert_eq!(
            tiles
                .holding(uv(256.0, 0.0, 300.0, 128.0))
                .map(|(tile, _)| tile),
            Some(2),
            "the padded last column, up to the edges"
        );
        assert_eq!(tiles.holding(uv(120.0, 0.0, 136.0, 32.0)), None);
        assert_eq!(tiles.holding(uv(0.0, 100.0, 32.0, 140.0)), None);
    }

    #[test]
    fn degenerate_sizes_neither_panic_nor_divide_by_zero() {
        assert_eq!(
            Layout::for_image(0, 0, 0..=0),
            Layout {
                width: 1,
                height: 1,
                image_width: 1,
                image_height: 1
            }
        );
        assert_eq!(
            Layout::for_image(u32::MAX, 3, 1..=u32::MAX),
            Layout {
                width: 1 << 31,
                height: 4,
                image_width: 1 << 31,
                image_height: 3
            }
        );
        let empty = Layout {
            width: 0,
            height: 0,
            image_width: 0,
            image_height: 0,
        };
        assert_eq!(empty.uv(1.0, 1.0), (0.0, 0.0));
        let mut written = 0;
        for (data, layout) in [
            (image(0, 0, |_, _| [1; 4]), Layout::for_image(0, 0, 8..=8)),
            (
                TextureData {
                    width: 4,
                    height: 4,
                    pixels: vec![0; 12],
                    ..Default::default()
                },
                Layout::for_image(4, 4, 8..=8),
            ),
            (
                image(2, 2, |_, _| [1; 4]),
                Layout {
                    image_width: 0,
                    ..Layout::for_image(2, 2, 8..=8)
                },
            ),
        ] {
            image_texels(&data, layout, |_, _, _| written += 1);
        }
        assert_eq!(written, 0, "nothing to read from: nothing written");
    }
}
