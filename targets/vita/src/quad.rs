use ember_quad2d::console;
use ember_quad2d::draw::Quad;
use ember_quad2d::texture::Layout;

use crate::sys::Vertex;

pub fn vertices(quad: &Quad, layout: Layout) -> [Vertex; 4] {
    console::corners(quad, layout, |x, y, u, v, color| Vertex {
        x,
        y,
        u,
        v,
        color,
    })
}

#[cfg(test)]
mod tests {
    use ember_quad2d::draw::Adjust;

    use super::*;

    #[test]
    fn colour_adjust_passes_add_up_to_the_desktop_formula() {
        let tint = 0x80_40_80_ff_u32;
        let adjust = Adjust {
            add: 0x00_00_00_40,
            sub: 0x00_20_00_00,
            saturation: 51,
        };
        let passes: Vec<_> = console::adjust_passes(adjust, [tint; 4]).collect();
        let a = 128.0 / 255.0;
        let channel = |c: u32, i: usize| ((c >> (i * 8)) & 0xff) as f32;
        let mut dst = [0.0f32; 3];
        for pass in &passes {
            let c = pass.colors[0];
            for (i, d) in dst.iter_mut().enumerate() {
                let src = channel(c, i);
                *d = match pass.blend {
                    console::BLEND_ALPHA => *d * (1.0 - a) + src * a,
                    console::BLEND_ADDITIVE => *d + src * a,
                    _ => *d - src * a,
                };
            }
        }
        let s = 0.2;
        let luma = (1.0 - s) * (0.2126 * 255.0 + 0.7152 * 128.0 + 0.0722 * 64.0);
        let expected = [
            a * (s * 255.0 + luma + a * 64.0),
            a * (s * 128.0 + luma),
            a * (s * 64.0 + luma - a * 32.0),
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
