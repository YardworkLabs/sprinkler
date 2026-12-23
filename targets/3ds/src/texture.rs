use crate::cache::Format;
use ember_3ds_texture::Format as Texels;
pub use ember_3ds_texture::tiled_index;
use ember_core::ember_gfx::{TextureData, TextureFormat};
use ember_quad2d::mask::Mask;
use ember_quad2d::texture::{Layout, image_rows};
use std::ops::Range;
#[cfg(unix)]
use std::sync::LazyLock;

pub const MIN_SIZE: u32 = 8;
pub const MAX_SIZE: u32 = 1024;

pub fn layout(width: u32, height: u32) -> Layout {
    Layout::for_image(width, height, MIN_SIZE..=MAX_SIZE)
}

pub fn st(layout: Layout, u: f32, v: f32) -> (f32, f32) {
    let (s, t) = layout.uv(u, v);
    (s, 1.0 - t)
}

pub fn gpu_format(format: Format) -> i32 {
    texels(format).map_or(GPU_A8, |texels| texels as i32)
}

const GPU_A8: i32 = 8;

fn texels(format: Format) -> Option<Texels> {
    match format {
        Format::Rgba8 => Some(Texels::Rgba8),
        Format::Rgba4 => Some(Texels::Rgba4),
        Format::Rgba5551 => Some(Texels::Rgba5551),
        Format::Rgb565 => Some(Texels::Rgb565),
        Format::A8 => None,
    }
}

pub fn format(texels: Texels) -> Format {
    match texels {
        Texels::Rgba8 => Format::Rgba8,
        Texels::Rgba4 => Format::Rgba4,
        Texels::Rgba5551 => Format::Rgba5551,
        Texels::Rgb565 => Format::Rgb565,
    }
}

pub fn image_format(data: &TextureData) -> Format {
    if data
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .all(|&[.., a]| a == 255)
    {
        return Format::Rgb565;
    }
    format(Texels::for_alpha(
        data.pixels.iter().skip(3).step_by(4).copied(),
    ))
}

pub fn upload_format(data: &TextureData, sixteen_bit: bool) -> Format {
    if sixteen_bit {
        image_format(data)
    } else {
        Format::Rgba8
    }
}

pub fn tile_a8(pixels: &[u8], width: u32, [x, y, w, h]: [u32; 4], layout: Layout, out: &mut [u8]) {
    for row in y..y + h {
        let line = &pixels[(row * width) as usize..];
        for column in x..x + w {
            out[tiled_index(column, row, layout.width)] = line[column as usize];
        }
    }
}

pub fn tile_mask(mask: &Mask, layout: Layout, out: &mut [u8]) {
    out.fill(0);
    mask.rasterize(|column, row, coverage| out[tiled_index(column, row, layout.width)] = coverage);
}

pub fn tile_rgba8(data: &TextureData, layout: Layout, out: &mut [u8]) {
    tile_image(data, layout, Format::Rgba8, 0..layout.height, out);
}

pub fn tile_image(
    data: &TextureData,
    layout: Layout,
    format: Format,
    rows: Range<u32>,
    out: &mut [u8],
) {
    let texels = texels(format).expect("an image format, not A8");
    #[cfg(unix)]
    if texels == Texels::Rgb565 && tile_opaque(data, layout, rows.clone(), out) {
        return;
    }
    image_rows(data, layout, rows, |x, row, rgba| {
        texels.put(out, tiled_index(x, row, layout.width), rgba)
    });
}

#[cfg(unix)]
unsafe extern "C" {
    fn e3ds_tile_opaque(
        rgba: *const u8,
        width: usize,
        rows: usize,
        channels: *const [u16; 256],
        out: *mut u32,
    );
}

#[cfg(unix)]
fn tile_opaque(data: &TextureData, layout: Layout, rows: Range<u32>, out: &mut [u8]) -> bool {
    let (width, height) = (layout.width as usize, layout.height as usize);
    let whole = (data.width, data.height) == (layout.width, layout.height)
        && (layout.image_width, layout.image_height) == (layout.width, layout.height);
    if !whole
        || data.format == TextureFormat::Rgba8Unorm
        || data.pixels.len() < width * height * 4
        || !out.as_ptr().cast::<u32>().is_aligned()
    {
        return false;
    }
    let (from, to) = (rows.start as usize * width, rows.end as usize * width);
    let (pixels, out) = (&data.pixels[from * 4..to * 4], &mut out[from * 2..to * 2]);
    // SAFETY: both slices hold these rows, which are whole tiles, and `out` is aligned for two texels at a
    // time.
    unsafe {
        e3ds_tile_opaque(
            pixels.as_ptr(),
            width,
            rows.len(),
            RGB565_CHANNELS.as_ptr(),
            out.as_mut_ptr().cast(),
        )
    };
    true
}

#[cfg(unix)]
static RGB565_CHANNELS: LazyLock<[[u16; 256]; 3]> = LazyLock::new(|| {
    [0, 1, 2].map(|channel| {
        std::array::from_fn(|v| {
            let (mut rgba, mut texel) = ([0, 0, 0, 255], [0; 2]);
            rgba[channel] = v as u8;
            Texels::Rgb565.put(&mut texel, 0, rgba);
            u16::from_le_bytes(texel)
        })
    })
});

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

    #[test]
    fn images_get_power_of_two_textures_between_8_and_1024_with_t_up() {
        assert_eq!(
            layout(3, 3),
            Layout {
                width: 8,
                height: 8,
                image_width: 3,
                image_height: 3
            }
        );
        assert_eq!(
            layout(4000, 1),
            Layout {
                width: 1024,
                height: 8,
                image_width: 1024,
                image_height: 1
            }
        );
        let layout = layout(30, 20);
        assert_eq!(st(layout, 0.0, 0.0), (0.0, 1.0));
        assert_eq!(st(layout, 1.0, 1.0), (30.0 / 32.0, 1.0 - 20.0 / 32.0));
    }

    #[test]
    fn rows_keep_the_image_order_and_texels_are_abgr() {
        let data = image(2, 2, |x, y| [x as u8 * 100, y as u8 * 100, 7, 255]);
        let layout = layout(2, 2);
        let mut out = vec![0; layout.byte_len()];
        tile_rgba8(&data, layout, &mut out);
        let texel = |x, row| {
            let at = tiled_index(x, row, layout.width) * 4;
            [out[at], out[at + 1], out[at + 2], out[at + 3]]
        };
        assert_eq!(texel(0, 0), [255, 7, 0, 0], "image (0, 0)");
        assert_eq!(texel(1, 0), [255, 7, 0, 100], "image (1, 0)");
        assert_eq!(texel(0, 1), [255, 7, 100, 0], "image (0, 1)");
        assert_eq!(texel(5, 1), texel(1, 1), "padding repeats the right edge");
        assert_eq!(texel(1, 7), texel(1, 1), "padding repeats the bottom edge");
    }

    #[test]
    fn run_time_images_go_16_bit_by_what_their_alpha_holds() {
        let opaque = image(2, 2, |x, _| [x as u8 * 255, 0, 0, 255]);
        let cut_out = image(2, 2, |x, _| [0, 0, 0, x as u8 * 255]);
        let soft = image(2, 2, |x, _| [0, 0, 0, x as u8 * 100]);
        assert_eq!(
            [&opaque, &cut_out, &soft].map(image_format),
            [Format::Rgb565, Format::Rgba5551, Format::Rgba4]
        );
        assert_eq!(
            [&opaque, &cut_out, &soft].map(|data| upload_format(data, false)),
            [Format::Rgba8; 3]
        );
        assert_eq!(upload_format(&soft, true), Format::Rgba4);
        let layout = layout(2, 2);
        let mut out = vec![0; layout.texels() * 2];
        tile_image(&opaque, layout, Format::Rgb565, 0..layout.height, &mut out);
        let texel = |x, row| {
            u16::from_le_bytes([
                out[tiled_index(x, row, 8) * 2],
                out[tiled_index(x, row, 8) * 2 + 1],
            ])
        };
        assert_eq!(
            (texel(0, 0), texel(1, 1), texel(7, 7)),
            (0, 31 << 11, 31 << 11)
        );
        assert_eq!(
            [
                Format::Rgba8,
                Format::A8,
                Format::Rgba5551,
                Format::Rgb565,
                Format::Rgba4
            ]
            .map(gpu_format),
            [0, 8, 2, 3, 4],
            "GPU_TEXCOLOR"
        );
    }

    #[cfg(unix)]
    #[test]
    fn rgb565_channels_make_every_texel_put_makes() {
        let [red, green, blue] = &*RGB565_CHANNELS;
        for rgb in 0..1u32 << 24 {
            let [r, g, b, _] = rgb.to_le_bytes();
            let mut texel = [0; 2];
            Texels::Rgb565.put(&mut texel, 0, [r, g, b, 255]);
            assert_eq!(
                red[usize::from(r)] | green[usize::from(g)] | blue[usize::from(b)],
                u16::from_le_bytes(texel),
                "{rgb:06x}"
            );
        }
    }

    #[test]
    fn images_the_size_of_their_texture_tile_as_resampled_ones_do() {
        let mut seed = 0x9e37_79b9u32;
        let mut byte = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        };
        for (width, height) in [(8, 8), (16, 8), (8, 32), (128, 128), (256, 64)] {
            let pixels: Vec<u8> = (0..width * height * 4)
                .map(|i| {
                    if i % 4 == 3 && height > 8 {
                        255
                    } else {
                        byte()
                    }
                })
                .collect();
            for srgb in [true, false] {
                let data = TextureData {
                    width,
                    height,
                    pixels: pixels.clone(),
                    format: if srgb {
                        TextureFormat::Rgba8Srgb
                    } else {
                        TextureFormat::Rgba8Unorm
                    },
                    ..Default::default()
                };
                let layout = layout(width, height);
                for format in [
                    Format::Rgba8,
                    Format::Rgba5551,
                    Format::Rgb565,
                    Format::Rgba4,
                ] {
                    let texels = texels(format).unwrap();
                    let mut expected = vec![0; layout.texels() * format.texel_bytes()];
                    image_rows(&data, layout, 0..height, |x, row, rgba| {
                        texels.put(&mut expected, tiled_index(x, row, layout.width), rgba)
                    });
                    let mut out = vec![0; expected.len()];
                    for band in (0..height).step_by(8) {
                        tile_image(&data, layout, format, band..band + 8, &mut out);
                    }
                    assert!(out == expected, "{width}x{height} {format:?} srgb={srgb}");
                }
            }
        }
    }

    #[test]
    fn an_a8_region_lands_on_its_tiled_texels_only() {
        let layout = layout(16, 16);
        let pixels: Vec<u8> = (0..=255).collect();
        let mut out = vec![7; layout.texels()];
        tile_a8(&pixels, 16, [9, 2, 3, 2], layout, &mut out);
        for row in 0..16 {
            for x in 0..16 {
                let inside = (9..12).contains(&x) && (2..4).contains(&row);
                assert_eq!(
                    out[tiled_index(x, row, 16)],
                    if inside { (row * 16 + x) as u8 } else { 7 },
                    "texel ({x}, {row})"
                );
            }
        }
    }

    #[test]
    fn a_mask_is_tiled_and_its_padding_is_clear() {
        let mask = Mask {
            size: (10, 3),
            rect: [0.0, 0.0, 10.0, 3.0],
            radii: [0.0; 4],
            widths: [0.0; 4],
            plane: ember_quad2d::mask::Plane::Fill,
        };
        let layout = layout(10, 3);
        let mut out = vec![9; layout.texels()];
        tile_mask(&mask, layout, &mut out);
        for row in 0..layout.height {
            for x in 0..layout.width {
                assert_eq!(
                    out[tiled_index(x, row, layout.width)],
                    if x < 10 && row < 3 { 255 } else { 0 },
                    "texel ({x}, {row})"
                );
            }
        }
    }
}
