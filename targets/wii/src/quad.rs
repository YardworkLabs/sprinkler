use ember_quad2d::console;
use ember_quad2d::draw::Quad;
use ember_quad2d::texture::Layout;

use crate::sys::Vertex;

pub fn gx_color(color: u32) -> u32 {
    color.swap_bytes()
}

pub fn vertices(quad: &Quad, layout: Layout) -> [Vertex; 4] {
    let [tl, tr, bl, br] = console::corners(quad, layout, |x, y, u, v, color| Vertex {
        x,
        y,
        color: gx_color(color),
        u,
        v,
    });
    [tl, tr, br, bl]
}

#[cfg(test)]
mod tests {
    use ember_core::Vec2;
    use ember_quad2d::draw::{FULL_UV, Source, WHITE};

    use super::*;

    #[test]
    fn corners_go_round_the_quad_with_red_in_the_high_byte() {
        let layout = crate::texture::layout(30, 20);
        let mut quad = Quad::new(
            Source::Texture(1),
            Vec2::new(100.0, 50.0),
            Vec2::new(20.0, 10.0),
            0.0,
            FULL_UV,
            WHITE,
        );
        quad.colors = [0x11_22_33_44, 0x55_66_77_88, 0x99_aa_bb_cc, 0xdd_ee_ff_00];
        let v = vertices(&quad, layout);
        assert_eq!(
            v.map(|v| (v.x, v.y)),
            [(90.0, 45.0), (110.0, 45.0), (110.0, 55.0), (90.0, 55.0)]
        );
        assert_eq!((v[2].u, v[2].v), (30.0 / 32.0, 20.0 / 32.0));
        assert_eq!(
            v.map(|v| v.color),
            [0x44_33_22_11, 0x88_77_66_55, 0x00_ff_ee_dd, 0xcc_bb_aa_99],
            "bottom-right before bottom-left"
        );
    }
}
