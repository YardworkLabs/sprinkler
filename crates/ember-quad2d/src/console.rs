use crate::draw::{Adjust, Blend, Mat4, Quad};
use crate::texture::Layout;

pub const BLEND_ALPHA: u8 = 0;
pub const BLEND_ADDITIVE: u8 = 1;
pub const BLEND_OPAQUE: u8 = 2;
pub const BLEND_PREMULTIPLIED: u8 = 3;
pub const BLEND_SUBTRACT: u8 = 4;

pub fn blend_code(blend: Blend) -> u8 {
    match blend {
        Blend::Alpha => BLEND_ALPHA,
        Blend::Additive => BLEND_ADDITIVE,
        Blend::Opaque => BLEND_OPAQUE,
        Blend::Premultiplied => BLEND_PREMULTIPLIED,
    }
}

pub fn corners<V>(
    quad: &Quad,
    layout: Layout,
    vertex: impl Fn(f32, f32, f32, f32, u32) -> V,
) -> [V; 4] {
    let (sin, cos) = quad.angle.sin_cos();
    let (hx, hy) = (quad.size.x * 0.5, quad.size.y * 0.5);
    let [u0, v0, u1, v1] = quad.uv;
    let corner = |x: f32, y: f32, u: f32, v: f32, color: u32| {
        let (u, v) = layout.uv(u, v);
        vertex(
            quad.center.x + x * cos - y * sin,
            quad.center.y + x * sin + y * cos,
            u,
            v,
            color,
        )
    };
    let c = quad.colors;
    [
        corner(-hx, -hy, u0, v0, c[0]),
        corner(hx, -hy, u1, v0, c[1]),
        corner(-hx, hy, u0, v1, c[2]),
        corner(hx, hy, u1, v1, c[3]),
    ]
}

pub fn projection(view: &Mat4, width: f32, height: f32) -> [f32; 16] {
    let ortho: Mat4 = [
        [2.0 / width, 0.0, 0.0, -1.0],
        [0.0, -2.0 / height, 0.0, 1.0],
        [0.0, 0.0, 0.0, 0.5],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let c: Mat4 = std::array::from_fn(|i| {
        std::array::from_fn(|j| (0..4).map(|k| ortho[i][k] * view[k][j]).sum())
    });
    let mut rows = [0.0; 16];
    for j in 0..4 {
        rows[j] = c[j][0];
        rows[4 + j] = c[j][1];
        rows[12 + j] = c[j][3];
    }
    rows
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pass {
    pub blend: u8,
    pub plane: Option<u8>,
    pub colors: [u32; 4],
}

pub const ALPHA_PLANE: u8 = 3;
pub const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

pub fn adjust_passes(adjust: Adjust, colors: [u32; 4]) -> impl Iterator<Item = Pass> {
    let s = f32::from(adjust.saturation) / 255.0;
    let byte = |x: f32| (x.clamp(0.0, 255.0) + 0.5) as u32;
    let channel = |c: u32, i: usize| ((c >> (i * 8)) & 0xff) as f32;
    let each = |f: &dyn Fn(u32) -> u32| colors.map(|c| f(c) | (c & 0xff00_0000));
    let mut passes = [None; 6];
    passes[0] = Some(Pass {
        blend: BLEND_ALPHA,
        plane: None,
        colors: each(&|c| {
            byte(s * channel(c, 0)) | byte(s * channel(c, 1)) << 8 | byte(s * channel(c, 2)) << 16
        }),
    });
    if adjust.saturation < 255 {
        for (k, luma) in LUMA.into_iter().enumerate() {
            let grey = |c: u32| byte((1.0 - s) * luma * channel(c, k)) * 0x01_01_01;
            passes[1 + k] = Some(Pass {
                blend: BLEND_ADDITIVE,
                plane: Some(k as u8),
                colors: each(&grey),
            });
        }
    }
    for (pass, (amount, blend)) in passes[4..]
        .iter_mut()
        .zip([(adjust.add, BLEND_ADDITIVE), (adjust.sub, BLEND_SUBTRACT)])
    {
        if amount != 0 {
            let scaled = |c: u32| {
                let a = channel(c, 3) / 255.0;
                byte(a * channel(amount, 0))
                    | byte(a * channel(amount, 1)) << 8
                    | byte(a * channel(amount, 2)) << 16
            };
            *pass = Some(Pass {
                blend,
                plane: Some(ALPHA_PLANE),
                colors: each(&scaled),
            });
        }
    }
    passes.into_iter().flatten()
}

pub fn adjusted_color(adjust: Adjust, color: u32) -> u32 {
    let s = f32::from(adjust.saturation) / 255.0;
    let channel = |c: u32, i: usize| ((c >> (i * 8)) & 0xff) as f32;
    let a = channel(color, 3) / 255.0;
    let luma: f32 = LUMA
        .iter()
        .enumerate()
        .map(|(k, w)| w * channel(color, k))
        .sum();
    (0..3).fold(color & 0xff00_0000, |out, i| {
        let x = s * channel(color, i)
            + (1.0 - s) * luma
            + a * (channel(adjust.add, i) - channel(adjust.sub, i));
        out | ((x.clamp(0.0, 255.0) + 0.5) as u32) << (i * 8)
    })
}

#[cfg(test)]
mod tests {
    use ember_core::Vec2;

    use super::*;
    use crate::draw::{FULL_UV, IDENTITY, Source, WHITE};

    fn apply(rows: &[f32; 16], x: f32, y: f32) -> [f32; 4] {
        std::array::from_fn(|j| x * rows[j] + y * rows[4 + j] + 0.5 * rows[8 + j] + rows[12 + j])
    }

    #[test]
    fn blends_keep_the_shims_numbers() {
        let blends = [
            Blend::Alpha,
            Blend::Additive,
            Blend::Opaque,
            Blend::Premultiplied,
        ];
        assert_eq!(blends.map(blend_code), [0, 1, 2, 3]);
    }

    #[test]
    fn corners_turn_clockwise_and_mirror_with_a_negative_size() {
        let layout = Layout::for_image(30, 20, 8..=2048);
        let quad = Quad::new(
            Source::Texture(1),
            Vec2::new(100.0, 50.0),
            Vec2::new(20.0, 10.0),
            0.0,
            FULL_UV,
            WHITE,
        );
        let make = |x, y, u, v, color| (x, y, u, v, color);
        let v = corners(&quad, layout, make);
        assert_eq!(
            [
                (v[0].0, v[0].1),
                (v[1].0, v[1].1),
                (v[2].0, v[2].1),
                (v[3].0, v[3].1)
            ],
            [(90.0, 45.0), (110.0, 45.0), (90.0, 55.0), (110.0, 55.0)]
        );
        assert_eq!(
            (v[0].2, v[0].3, v[3].2, v[3].3),
            (0.0, 0.0, 30.0 / 32.0, 20.0 / 32.0)
        );
        assert_eq!(v[0].4, 0xffff_ffff);
        let turned = corners(
            &Quad {
                angle: std::f32::consts::FRAC_PI_2,
                ..quad
            },
            layout,
            make,
        );
        let (x, y) = (turned[1].0, turned[1].1);
        assert!(
            (x - 105.0).abs() < 1e-4 && (y - 60.0).abs() < 1e-4,
            "the top-right corner goes below the centre: ({x}, {y})"
        );
        let mirrored = corners(
            &Quad {
                size: Vec2::new(-20.0, 10.0),
                ..quad
            },
            layout,
            make,
        );
        assert_eq!(
            (mirrored[0].0, mirrored[0].2),
            (110.0, 0.0),
            "the left uv is drawn on the right"
        );
    }

    #[test]
    fn the_identity_view_maps_the_window_onto_clip_space() {
        let rows = projection(&IDENTITY, 960.0, 544.0);
        assert_eq!(apply(&rows, 0.0, 0.0), [-1.0, 1.0, 0.5, 1.0]);
        assert_eq!(apply(&rows, 960.0, 544.0), [1.0, -1.0, 0.5, 1.0]);
        assert_eq!(apply(&rows, 480.0, 136.0), [0.0, 0.5, 0.5, 1.0]);
    }

    #[test]
    fn a_view_with_w_keeps_its_perspective() {
        let view: Mat4 = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 2.0],
        ];
        let [x, y, z, w] = apply(&projection(&view, 960.0, 544.0), 960.0, 544.0);
        assert_eq!(
            (x / w, y / w, z / w, w),
            (0.0, 0.0, 0.5, 2.0),
            "window (480, 272) is the centre"
        );
    }

    #[test]
    fn colour_adjust_makes_a_pass_for_each_term() {
        let adjust = Adjust {
            add: 0x00_00_00_40,
            sub: 0x00_20_00_00,
            saturation: 51,
        };
        let passes: Vec<_> = adjust_passes(adjust, [0x80_40_80_ff; 4])
            .map(|p| (p.blend, p.plane))
            .collect();
        assert_eq!(
            passes,
            [
                (BLEND_ALPHA, None),
                (BLEND_ADDITIVE, Some(0)),
                (BLEND_ADDITIVE, Some(1)),
                (BLEND_ADDITIVE, Some(2)),
                (BLEND_ADDITIVE, Some(ALPHA_PLANE)),
                (BLEND_SUBTRACT, Some(ALPHA_PLANE)),
            ]
        );
    }

    #[test]
    fn full_saturation_without_an_add_is_one_plain_pass() {
        let passes: Vec<_> = adjust_passes(
            Adjust {
                add: 0,
                sub: 0,
                saturation: 255,
            },
            [0xffff_ffff; 4],
        )
        .collect();
        assert_eq!(
            passes,
            [Pass {
                blend: BLEND_ALPHA,
                plane: None,
                colors: [0xffff_ffff; 4]
            }]
        );
    }

    #[test]
    fn an_untextured_colour_is_adjusted_in_one_go() {
        let grey = Adjust {
            add: 0,
            sub: 0,
            saturation: 0,
        };
        assert_eq!(
            adjusted_color(grey, 0x80_00_00_ff),
            0x80_36_36_36,
            "red's luma, 0.2126 * 255"
        );
        let tinted = Adjust {
            add: 0x00_00_00_ff,
            sub: 0x00_ff_00_00,
            saturation: 255,
        };
        assert_eq!(
            adjusted_color(tinted, 0xff_80_80_80),
            0xff_00_80_ff,
            "the add and the subtract saturate"
        );
        assert_eq!(
            adjusted_color(
                Adjust {
                    add: 0x00_00_00_40,
                    sub: 0,
                    saturation: 255
                },
                0x80_00_00_00
            ),
            0x80_00_00_20,
            "scaled by alpha"
        );
    }
}
