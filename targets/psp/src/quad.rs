use ember_quad2d::console;
use ember_quad2d::draw::Quad;
use ember_quad2d::texture::Layout;

use crate::sys::Vertex;

pub fn vertices(quad: &Quad, layout: Layout) -> [Vertex; 4] {
    console::corners(quad, layout, |x, y, u, v, color| Vertex {
        u,
        v,
        color,
        x,
        y,
        z: 0.0,
    })
}

#[cfg(test)]
mod tests {
    use ember_core::Vec2;
    use ember_quad2d::draw::{Adjust, FULL_UV, Source, WHITE};

    use super::*;

    #[test]
    fn vertices_sit_at_z_zero_with_the_layouts_uv() {
        let layout = Layout::for_image(30, 20, 16..=512);
        let quad = Quad::new(
            Source::Texture(1),
            Vec2::new(100.0, 50.0),
            Vec2::new(20.0, 10.0),
            0.0,
            FULL_UV,
            WHITE,
        );
        let v = vertices(&quad, layout);
        assert_eq!(
            (v[3].x, v[3].y, v[3].u, v[3].v),
            (110.0, 55.0, 30.0 / 32.0, 20.0 / 32.0)
        );
        assert_eq!((v[0].color, v[0].z), (0xffff_ffff, 0.0));
    }

    #[test]
    fn colour_adjust_passes_add_up_to_the_desktop_formula() {
        let tint = 0x80_40_80_ff_u32;
        let adjust = Adjust {
            add: 0x00_00_00_40,
            sub: 0x00_20_00_00,
            saturation: 51,
        };
        let passes: Vec<_> = console::adjust_passes(adjust, [tint; 4]).collect();
        let (a, tint_a) = (128.0 / 255.0, 128.0 / 255.0);
        let channel = |c: u32, i: usize| ((c >> (i * 8)) & 0xff) as f32;
        let mut dst = [0.0f32; 3];
        for pass in &passes {
            let c = pass.colors[0];
            let (texel, alpha) = match pass.plane {
                None => (1.0, a * tint_a),
                Some(console::ALPHA_PLANE) => (a, a * tint_a),
                Some(_) => (a, tint_a),
            };
            for (i, d) in dst.iter_mut().enumerate() {
                let src = texel * channel(c, i);
                *d = match pass.blend {
                    console::BLEND_ALPHA => *d * (1.0 - alpha) + src * alpha,
                    console::BLEND_ADDITIVE => *d + src * alpha,
                    _ => *d - src * alpha,
                };
            }
        }
        let ca = a * tint_a;
        let s = 0.2;
        let luma = (1.0 - s) * (0.2126 * 255.0 + 0.7152 * 128.0 + 0.0722 * 64.0);
        let expected = [
            ca * (s * 255.0 + luma + ca * 64.0),
            ca * (s * 128.0 + luma),
            ca * (s * 64.0 + luma - ca * 32.0),
        ];
        for i in 0..3 {
            assert!(
                (dst[i] - expected[i]).abs() < 2.0,
                "channel {i}: {} against {}",
                dst[i],
                expected[i]
            );
        }
        assert!(
            passes.iter().all(|p| p.colors[0] >> 24 == 0x80),
            "alpha is the tint's"
        );
    }
}
