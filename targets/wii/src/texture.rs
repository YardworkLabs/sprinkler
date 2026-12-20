use ember_core::ember_gfx::TextureData;
use ember_quad2d::mask::Mask;
use ember_quad2d::texture::{Layout, image_texels};

pub const MIN_SIZE: u32 = 8;
pub const MAX_SIZE: u32 = 1024;
pub const UI_MAX_SIZE: u32 = if cfg!(target_abi = "gamecube") {
    512
} else {
    MAX_SIZE
};

pub fn layout(width: u32, height: u32) -> Layout {
    Layout::for_image(width, height, MIN_SIZE..=MAX_SIZE)
}

pub fn i8_offset(x: u32, row: u32, width: u32) -> usize {
    let block = (row / 4) * (width / 8) + x / 8;
    (block * 32 + (row % 4) * 8 + x % 8) as usize
}

pub fn rgba8_offset(x: u32, row: u32, width: u32) -> usize {
    let block = (row / 4) * (width / 4) + x / 4;
    (block * 64 + ((row % 4) * 4 + x % 4) * 2) as usize
}

pub fn rgba8(data: &TextureData, layout: Layout, out: &mut [u8]) {
    image_texels(data, layout, |x, row, [r, g, b, a]| {
        let at = rgba8_offset(x, row, layout.width);
        out[at] = a;
        out[at + 1] = r;
        out[at + 32] = g;
        out[at + 33] = b;
    });
}

pub fn mask(mask: &Mask, layout: Layout, out: &mut [u8]) {
    out.fill(0);
    mask.rasterize(|column, row, coverage| out[i8_offset(column, row, layout.width)] = coverage);
}

pub fn glyphs(pixels: &[u8], width: u32, [x, y, w, h]: [u32; 4], layout: Layout, out: &mut [u8]) {
    let (Some(right), Some(bottom)) = (x.checked_add(w), y.checked_add(h)) else {
        return;
    };
    if right > width.min(layout.width) || bottom > layout.height || out.len() < layout.texels() {
        return;
    }
    for row in y..bottom {
        let start = row as usize * width as usize;
        let Some(line) = pixels.get(start..start + width as usize) else {
            return;
        };
        for column in x..right {
            out[i8_offset(column, row, layout.width)] = line[column as usize];
        }
    }
}

#[cfg(test)]
mod tests {
    use ember_quad2d::mask::Plane;

    use super::*;

    #[test]
    fn i8_blocks_are_8_texels_by_4_rows_along_each_band() {
        let order: Vec<_> = [(0, 0), (7, 0), (0, 1), (7, 3), (8, 0), (0, 4), (15, 7)]
            .iter()
            .map(|&(x, y)| i8_offset(x, y, 16))
            .collect();
        assert_eq!(order, [0, 7, 8, 31, 32, 64, 127]);
    }

    #[test]
    fn rgba_texels_split_into_ar_and_gb_halves_of_each_block() {
        let data = TextureData {
            width: 2,
            height: 2,
            pixels: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16],
            ..Default::default()
        };
        let layout = layout(2, 2);
        assert_eq!((layout.width, layout.height), (8, 8));
        let mut out = vec![0; layout.byte_len()];
        rgba8(&data, layout, &mut out);
        assert_eq!(
            &out[..6],
            &[4, 1, 8, 5, 8, 5],
            "A and R of the first row, the right edge repeating"
        );
        assert_eq!(&out[32..36], &[2, 3, 6, 7], "G and B 32 bytes on");
        assert_eq!(&out[8..10], &[12, 9], "row 1 starts 4 texels on");
        let texel = |x: u32, row: u32| {
            let at = rgba8_offset(x, row, 8);
            [out[at + 1], out[at + 32], out[at + 33], out[at]]
        };
        assert_eq!(
            texel(5, 1),
            [13, 14, 15, 16],
            "the right edge repeats in the next block"
        );
        assert_eq!(
            texel(1, 6),
            [13, 14, 15, 16],
            "the bottom edge repeats in the next band"
        );
        assert_eq!(super::layout(5000, 1).width, 1024);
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
                    out[i8_offset(x, row, 32)],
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
        assert_eq!(out[i8_offset(10, 0, 16)], 0, "the padding is clear");
        assert_eq!(out[i8_offset(9, 2, 16)], 255);
    }

    #[test]
    fn glyph_regions_past_the_page_or_the_pixels_write_nothing() {
        let layout = layout(32, 16);
        let pixels = vec![1; 32 * 16];
        for region in [
            [30, 0, 4, 1],
            [0, 15, 1, 2],
            [u32::MAX, 0, 2, 1],
            [0, u32::MAX, 1, 2],
        ] {
            let mut out = vec![7; layout.texels()];
            glyphs(&pixels, 32, region, layout, &mut out);
            assert!(out.iter().all(|&t| t == 7), "{region:?}");
        }
        let mut out = vec![7; layout.texels()];
        glyphs(&pixels[..32 * 4], 32, [0, 0, 1, 8], layout, &mut out);
        assert_eq!(
            out.iter().filter(|&&t| t == 1).count(),
            4,
            "the rows the pixels hold"
        );
    }
}
