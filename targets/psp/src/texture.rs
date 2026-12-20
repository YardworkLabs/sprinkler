use ember_core::ember_gfx::TextureData;
use ember_quad2d::mask::Mask;
use ember_quad2d::texture::{Layout, image_texels};

pub const MIN_SIZE: u32 = 16;
pub const MAX_SIZE: u32 = 512;

pub fn layout(width: u32, height: u32) -> Layout {
    Layout::for_image(width, height, MIN_SIZE..=MAX_SIZE)
}

pub fn swizzled(x: u32, row: u32, pitch: u32) -> usize {
    let block = (row / 8) * (pitch / 16) + x / 16;
    (block * 128 + (row % 8) * 16 + x % 16) as usize
}

pub fn rgba8(data: &TextureData, layout: Layout, out: &mut [u8]) {
    let pitch = layout.width * 4;
    image_texels(data, layout, |x, row, rgba| {
        let at = swizzled(x * 4, row, pitch);
        if let Some(texel) = out.get_mut(at..at + 4) {
            texel.copy_from_slice(&rgba);
        }
    });
}

pub fn mask(mask: &Mask, layout: Layout, out: &mut [u8]) {
    out.fill(0);
    mask.rasterize(|column, row, coverage| {
        if column < layout.width
            && let Some(texel) = out.get_mut(swizzled(column, row, layout.width))
        {
            *texel = coverage;
        }
    });
}

pub fn glyphs(pixels: &[u8], width: u32, [x, y, w, h]: [u32; 4], layout: Layout, out: &mut [u8]) {
    let right = x.saturating_add(w).min(width).min(layout.width);
    let bottom = y.saturating_add(h).min(layout.height);
    for row in y..bottom {
        let Some(line) = pixels.get(row as usize * width as usize..) else {
            return;
        };
        for column in x..right {
            if let (Some(&coverage), Some(texel)) = (
                line.get(column as usize),
                out.get_mut(swizzled(column, row, layout.width)),
            ) {
                *texel = coverage;
            }
        }
    }
}

pub fn premultiply(rgba: &[u8], out: &mut [u8]) {
    for (texel, to) in rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(out.as_chunks_mut::<4>().0)
    {
        let a = u32::from(texel[3]);
        let scale = |c: u8| ((u32::from(c) * a + 127) / 255) as u8;
        *to = [scale(texel[0]), scale(texel[1]), scale(texel[2]), texel[3]];
    }
}

#[cfg(test)]
mod tests {
    use ember_quad2d::mask::Plane;

    use super::*;

    #[test]
    fn blocks_are_16_bytes_by_8_rows_along_each_band() {
        let order: Vec<_> = [(0, 0), (15, 0), (0, 1), (15, 7), (16, 0), (0, 8), (31, 15)]
            .iter()
            .map(|&(x, y)| swizzled(x, y, 32))
            .collect();
        assert_eq!(order, [0, 15, 16, 127, 128, 256, 511]);
    }

    #[test]
    fn rgba_texels_are_swizzled_and_padding_repeats_the_edge() {
        let data = TextureData {
            width: 2,
            height: 2,
            pixels: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16],
            ..Default::default()
        };
        let layout = layout(2, 2);
        assert_eq!((layout.width, layout.height), (16, 16));
        let mut out = vec![0; layout.byte_len()];
        rgba8(&data, layout, &mut out);
        let texel = |x: u32, row: u32| {
            let at = swizzled(x * 4, row, 64);
            [out[at], out[at + 1], out[at + 2], out[at + 3]]
        };
        assert_eq!(
            &out[..12],
            &[1, 2, 3, 4, 5, 6, 7, 8, 5, 6, 7, 8],
            "four texels a block row"
        );
        assert_eq!(
            &out[16..20],
            &[9, 10, 11, 12],
            "row 1 is the block's next 16 bytes"
        );
        assert_eq!(
            texel(9, 1),
            [13, 14, 15, 16],
            "the right edge repeats in the next block"
        );
        assert_eq!(
            texel(1, 12),
            [13, 14, 15, 16],
            "the bottom edge repeats in the next band"
        );
        assert_eq!(super::layout(5000, 1).width, 512);
    }

    #[test]
    fn glyph_regions_and_masks_land_on_their_texels() {
        let layout = layout(32, 16);
        let pixels: Vec<u8> = (0..=255).cycle().take(32 * 16).collect();
        let mut out = vec![7; layout.texels()];
        glyphs(&pixels, 32, [14, 6, 4, 3], layout, &mut out);
        for row in 0..16 {
            for x in 0..32 {
                let inside = (14..18).contains(&x) && (6..9).contains(&row);
                assert_eq!(
                    out[swizzled(x, row, 32)],
                    if inside {
                        pixels[(row * 32 + x) as usize]
                    } else {
                        7
                    },
                    "texel ({x}, {row})"
                );
            }
        }
        let full = Mask {
            size: (10, 3),
            rect: [0.0, 0.0, 10.0, 3.0],
            radii: [0.0; 4],
            widths: [0.0; 4],
            plane: Plane::Fill,
        };
        let layout = super::layout(10, 3);
        let mut out = vec![9; layout.texels()];
        mask(&full, layout, &mut out);
        assert_eq!(out.iter().filter(|&&c| c == 255).count(), 30);
        assert_eq!(out[swizzled(10, 0, 16)], 0, "the padding is clear");
        assert_eq!(out[swizzled(9, 2, 16)], 255);
    }

    #[test]
    fn regions_past_the_page_or_the_texture_write_nothing_outside() {
        let layout = layout(16, 16);
        let pixels = vec![5; 16 * 16];
        let mut out = vec![0; layout.texels()];
        glyphs(&pixels, 16, [12, 12, u32::MAX, u32::MAX], layout, &mut out);
        assert_eq!(out.iter().filter(|&&c| c == 5).count(), 16);
        glyphs(&pixels[..10], 16, [0, 0, 16, 16], layout, &mut out);
        assert_eq!(
            out.iter().filter(|&&c| c == 5).count(),
            26,
            "only the first row's ten pixels exist"
        );
        let mut short = vec![0; 8];
        glyphs(&pixels, 16, [0, 0, 16, 16], layout, &mut short);
        assert_eq!(short, [5; 8]);
    }

    #[test]
    fn premultiplied_texels_keep_their_alpha() {
        let mut out = [0; 8];
        premultiply(&[200, 100, 50, 128, 255, 255, 255, 0], &mut out);
        assert_eq!(out, [100, 50, 25, 128, 0, 0, 0, 0]);
    }
}
