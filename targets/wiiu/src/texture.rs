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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_linear_and_padding_repeats_the_edge() {
        let data = TextureData {
            width: 2,
            height: 2,
            pixels: (1..=16).collect(),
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
        assert_eq!(super::layout(5000, 1).width, MAX_SIZE);
    }
}
