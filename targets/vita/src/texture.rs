use ember_core::ember_gfx::TextureData;
use ember_quad2d::mask::Mask;
use ember_quad2d::texture::{Layout, image_texels};

pub const MIN_SIZE: u32 = 8;
pub const MAX_SIZE: u32 = 2048;

pub fn layout(width: u32, height: u32) -> Layout {
    Layout::for_image(width, height, MIN_SIZE..=MAX_SIZE)
}

pub fn rgba8(data: &TextureData, layout: Layout, out: &mut [u8]) {
    image_texels(data, layout, |x, row, rgba| {
        let at = (row * layout.width + x) as usize * 4;
        out[at..at + 4].copy_from_slice(&rgba);
    });
}

pub fn mask(mask: &Mask, layout: Layout, out: &mut [u8]) {
    out.fill(0);
    mask.rasterize(|column, row, coverage| out[(row * layout.width + column) as usize] = coverage);
}

pub fn glyphs(pixels: &[u8], width: u32, [x, y, w, h]: [u32; 4], layout: Layout, out: &mut [u8]) {
    for row in y..y + h {
        let (from, to) = (
            (row * width + x) as usize,
            (row * layout.width + x) as usize,
        );
        out[to..to + w as usize].copy_from_slice(&pixels[from..from + w as usize]);
    }
}

pub fn channels(rgba: &[u8], out: &mut [u8]) {
    let plane = rgba.len() / 2;
    for (i, &[r, g, b, a]) in rgba.as_chunks::<4>().0.iter().enumerate() {
        for (k, c) in [r, g, b, a].into_iter().enumerate() {
            out[k * plane + i * 2] = c;
            out[k * plane + i * 2 + 1] = a;
        }
    }
}

#[cfg(test)]
mod tests {
    use ember_quad2d::mask::Plane;

    use super::*;

    #[test]
    fn rows_are_linear_and_padding_repeats_the_edge() {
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
        assert_eq!(&out[..12], &[1, 2, 3, 4, 5, 6, 7, 8, 5, 6, 7, 8]);
        assert_eq!(&out[32..36], &[9, 10, 11, 12], "row 1 starts 8 texels in");
        assert_eq!(
            &out[7 * 32..7 * 32 + 4],
            &[9, 10, 11, 12],
            "the last row repeats the bottom one"
        );
        assert_eq!(super::layout(5000, 1).width, 2048);
    }

    #[test]
    fn glyph_regions_and_masks_land_on_their_texels() {
        let layout = layout(16, 16);
        let pixels: Vec<u8> = (0..=255).collect();
        let mut out = vec![7; layout.texels()];
        glyphs(&pixels, 16, [9, 2, 3, 2], layout, &mut out);
        for (i, &texel) in out.iter().enumerate() {
            let (x, row) = (i % 16, i / 16);
            let inside = (9..12).contains(&x) && (2..4).contains(&row);
            assert_eq!(
                texel,
                if inside { i as u8 } else { 7 },
                "texel ({x}, {row})"
            );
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
        assert_eq!(out[layout.width as usize * 3], 0, "the padding is clear");
    }

    #[test]
    fn channel_planes_pair_each_channel_with_alpha() {
        let rgba = [10, 20, 30, 40, 50, 60, 70, 80];
        let mut out = [0; 16];
        channels(&rgba, &mut out);
        assert_eq!(
            out,
            [
                10, 40, 50, 80, 20, 40, 60, 80, 30, 40, 70, 80, 40, 40, 80, 80
            ]
        );
    }
}
