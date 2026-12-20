use std::hash::{Hash, Hasher};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Plane {
    Fill,
    Border(u8),
    Shadow {
        shape: [f32; 4],
        radii: [f32; 4],
        sigma: f32,
        inset: bool,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct Mask {
    pub size: (u16, u16),
    pub rect: [f32; 4],
    pub radii: [f32; 4],
    pub widths: [f32; 4],
    pub plane: Plane,
}

impl PartialEq for Mask {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for Mask {}

impl Hash for Mask {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

pub fn quantize(v: f32) -> f32 {
    let q = (v * 16.0).round() / 16.0;
    if q == 0.0 { 0.0 } else { q }
}

impl Mask {
    fn key(&self) -> ((u16, u16), [[u32; 4]; 5], u32, u16) {
        let bits = |v: [f32; 4]| v.map(f32::to_bits);
        let (plane, shape, radii, sigma) = match self.plane {
            Plane::Fill => (0x100, [0.0; 4], [0.0; 4], 0.0),
            Plane::Border(sides) => (u16::from(sides), [0.0; 4], [0.0; 4], 0.0),
            Plane::Shadow {
                shape,
                radii,
                sigma,
                inset,
            } => (0x200 | u16::from(inset), shape, radii, sigma),
        };
        (
            self.size,
            [
                bits(self.rect),
                bits(self.radii),
                bits(self.widths),
                bits(shape),
                bits(radii),
            ],
            sigma.to_bits(),
            plane,
        )
    }

    pub fn rasterize(&self, mut put: impl FnMut(u32, u32, u8)) {
        for row in 0..u32::from(self.size.1) {
            for column in 0..u32::from(self.size.0) {
                let coverage = self.coverage(column as f32 + 0.5, row as f32 + 0.5);
                put(column, row, (coverage * 255.0 + 0.5) as u8);
            }
        }
    }

    pub fn coverage(&self, x: f32, y: f32) -> f32 {
        let p = [x, y];
        let (lo, hi) = ([self.rect[0], self.rect[1]], [self.rect[2], self.rect[3]]);
        let (r, w) = (self.radii, self.widths);
        if let Plane::Shadow {
            shape,
            radii,
            sigma,
            inset,
        } = self.plane
        {
            let m = shadow_mask(p, [shape[0], shape[1]], [shape[2], shape[3]], sigma, radii);
            let inside = coverage(sd_rrect(p, lo, hi, r));
            return if inset {
                (1.0 - m) * inside
            } else {
                m * (1.0 - inside)
            };
        }
        let outer = shape_coverage(p, lo, hi, r);
        if w.iter().all(|&w| w <= 0.0) {
            return if self.plane == Plane::Fill {
                outer
            } else {
                0.0
            };
        }
        let mut inner = coverage(sd_inset(p, lo, hi, r, w));
        let thin = (2.0 - w.iter().copied().fold(0.0, f32::max)).clamp(0.0, 1.0);
        if thin > 0.0 {
            let boxed = box_coverage(
                p,
                [lo[0] + w[3], lo[1] + w[0]],
                [hi[0] - w[1], hi[1] - w[2]],
            );
            inner = inner.min(1.0 + (boxed - 1.0) * thin);
        }
        let border = if outer > 0.0 {
            (1.0 - inner / outer).clamp(0.0, 1.0)
        } else {
            0.0
        };
        match self.plane {
            Plane::Fill => (1.0 - border) * outer,
            Plane::Border(sides) => {
                let depth = |d: f32, w: f32| if w > 0.0 { d / w } else { 1e9 };
                let depths = [
                    depth(y - lo[1], w[0]),
                    depth(hi[0] - x, w[1]),
                    depth(hi[1] - y, w[2]),
                    depth(x - lo[0], w[3]),
                ];
                let side =
                    (1..4).fold(0, |best, i| if depths[i] < depths[best] { i } else { best });
                if sides & (1 << side) != 0 {
                    border * outer
                } else {
                    0.0
                }
            }
            Plane::Shadow { .. } => unreachable!(),
        }
    }
}

fn sd_rrect(p: [f32; 2], lo: [f32; 2], hi: [f32; 2], r: [f32; 4]) -> f32 {
    if hi[0] <= lo[0] || hi[1] <= lo[1] {
        return 1e6;
    }
    let (hx, hy) = ((hi[0] - lo[0]) * 0.5, (hi[1] - lo[1]) * 0.5);
    let (dx, dy) = (p[0] - (lo[0] + hx), p[1] - (lo[1] + hy));
    let rad = corner(r, dx, dy).clamp(0.0, hx.min(hy));
    let (qx, qy) = (dx.abs() - hx + rad, dy.abs() - hy + rad);
    qx.max(qy).min(0.0) + qx.max(0.0).hypot(qy.max(0.0)) - rad
}

fn corner(r: [f32; 4], dx: f32, dy: f32) -> f32 {
    match (dx > 0.0, dy < 0.0) {
        (false, true) => r[0],
        (true, true) => r[1],
        (true, false) => r[2],
        (false, false) => r[3],
    }
}

fn sd_inset(p: [f32; 2], lo: [f32; 2], hi: [f32; 2], r: [f32; 4], w: [f32; 4]) -> f32 {
    let corners = [
        w[3].max(w[0]),
        w[0].max(w[1]),
        w[1].max(w[2]),
        w[2].max(w[3]),
    ];
    sd_rrect(
        p,
        [lo[0] + w[3], lo[1] + w[0]],
        [hi[0] - w[1], hi[1] - w[2]],
        std::array::from_fn(|i| (r[i] - corners[i]).max(0.0)),
    )
}

fn coverage(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

fn shape_coverage(p: [f32; 2], lo: [f32; 2], hi: [f32; 2], r: [f32; 4]) -> f32 {
    let sdf = coverage(sd_rrect(p, lo, hi, r));
    let (w, h) = (hi[0] - lo[0], hi[1] - lo[1]);
    let small = (2.0 - w.min(h)).clamp(0.0, 1.0);
    if small <= 0.0 || w <= 0.0 || h <= 0.0 {
        return sdf;
    }
    let rc = r.map(|r| r.clamp(0.0, w.min(h) * 0.5));
    let rounded =
        (1.0 - std::f32::consts::FRAC_PI_4) * rc.iter().map(|r| r * r).sum::<f32>() / (w * h);
    sdf.min(1.0 + (box_coverage(p, lo, hi) * (1.0 - rounded) - 1.0) * small)
}

fn box_coverage(p: [f32; 2], lo: [f32; 2], hi: [f32; 2]) -> f32 {
    let axis = |i: usize| ((p[i] + 0.5).min(hi[i]) - (p[i] - 0.5).max(lo[i])).clamp(0.0, 1.0);
    axis(0) * axis(1)
}

fn gaussian(x: f32, sigma: f32) -> f32 {
    (-(x * x) / (2.0 * sigma * sigma)).exp() / (2.506_628_3 * sigma)
}

fn erf(x: f32) -> f32 {
    let a = x.abs();
    let y = 1.0 + (0.278_393 + (0.230_389 + 0.078_108 * (a * a)) * a) * a;
    let y = y * y;
    x.signum() - x.signum() / (y * y)
}

fn shadow_x(x: f32, y: f32, sigma: f32, corner: f32, h: [f32; 2]) -> f32 {
    let delta = (h[1] - corner - y.abs()).min(0.0);
    let curved = h[0] - corner + (corner * corner - delta * delta).max(0.0).sqrt();
    let integral = |v: f32| 0.5 + 0.5 * erf(v * (std::f32::consts::FRAC_1_SQRT_2 / sigma));
    integral(x + curved) - integral(x - curved)
}

fn shadow_mask(p: [f32; 2], lo: [f32; 2], hi: [f32; 2], sigma: f32, r: [f32; 4]) -> f32 {
    if hi[0] <= lo[0] || hi[1] <= lo[1] {
        return 0.0;
    }
    if sigma < 0.25 {
        return coverage(sd_rrect(p, lo, hi, r));
    }
    let h = [(hi[0] - lo[0]) * 0.5, (hi[1] - lo[1]) * 0.5];
    let (dx, dy) = (p[0] - (lo[0] + h[0]), p[1] - (lo[1] + h[1]));
    let corner = corner(r, dx, dy).clamp(0.0, h[0].min(h[1]));
    let (low, high) = (dy - h[1], dy + h[1]);
    let start = (-3.0 * sigma).clamp(low, high);
    let step = ((3.0 * sigma).clamp(low, high) - start) / 4.0;
    let value: f32 = (0..4)
        .map(|i| {
            let y = start + step * (i as f32 + 0.5);
            shadow_x(dx, dy - y, sigma, corner, h) * gaussian(y, sigma) * step
        })
        .sum();
    value.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(plane: Plane, radii: [f32; 4], widths: [f32; 4]) -> Mask {
        Mask {
            size: (20, 10),
            rect: [0.0, 0.0, 20.0, 10.0],
            radii,
            widths,
            plane,
        }
    }

    #[test]
    fn a_plain_rect_covers_its_pixels() {
        let m = mask(Plane::Fill, [0.0; 4], [0.0; 4]);
        assert_eq!(
            (
                m.coverage(0.5, 0.5),
                m.coverage(19.5, 9.5),
                m.coverage(20.5, 5.0)
            ),
            (1.0, 1.0, 0.0)
        );
        assert_eq!(
            mask(Plane::Border(15), [0.0; 4], [0.0; 4]).coverage(0.5, 0.5),
            0.0
        );
    }

    #[test]
    fn rasterizing_visits_every_texel_once_with_its_coverage_byte() {
        let m = Mask {
            size: (3, 2),
            ..mask(Plane::Fill, [0.0; 4], [0.0; 4])
        };
        let mut texels = Vec::new();
        m.rasterize(|x, row, coverage| texels.push((x, row, coverage)));
        assert_eq!(
            texels,
            [
                (0, 0, 255),
                (1, 0, 255),
                (2, 0, 255),
                (0, 1, 255),
                (1, 1, 255),
                (2, 1, 255)
            ]
        );
        let edge = Mask {
            size: (1, 1),
            rect: [0.0, 0.0, 0.5, 1.0],
            ..m
        };
        edge.rasterize(|_, _, coverage| assert_eq!(coverage, 128, "half covered"));
    }

    #[test]
    fn rounded_corners_cut_the_corner_pixels() {
        let m = mask(Plane::Fill, [4.0, 0.0, 0.0, 0.0], [0.0; 4]);
        assert_eq!(m.coverage(0.5, 0.5), 0.0, "outside the top-left arc");
        assert_eq!(m.coverage(19.5, 0.5), 1.0, "the top-right corner is square");
        assert!(m.coverage(1.5, 1.5) > 0.9, "inside the arc");
        assert!((0.5..0.8).contains(&m.coverage(0.5, 2.5)), "on the arc");
    }

    #[test]
    fn borders_take_the_edge_and_split_at_the_corners() {
        let widths = [2.0, 1.0, 2.0, 1.0];
        let fill = mask(Plane::Fill, [0.0; 4], widths);
        let top = mask(Plane::Border(1), [0.0; 4], widths);
        let left = mask(Plane::Border(8), [0.0; 4], widths);
        assert_eq!(
            (
                fill.coverage(10.5, 1.5),
                top.coverage(10.5, 1.5),
                left.coverage(10.5, 1.5)
            ),
            (0.0, 1.0, 0.0)
        );
        assert_eq!(
            (fill.coverage(10.5, 5.5), top.coverage(10.5, 5.5)),
            (1.0, 0.0)
        );
        assert_eq!(
            (top.coverage(0.5, 5.5), left.coverage(0.5, 5.5)),
            (0.0, 1.0)
        );
        assert_eq!(
            top.coverage(0.5, 0.5) + left.coverage(0.5, 0.5),
            1.0,
            "a corner pixel goes to one side"
        );
    }

    #[test]
    fn masks_are_equal_when_their_bits_are() {
        let hash = |m: &Mask| {
            let mut h = std::hash::DefaultHasher::new();
            m.hash(&mut h);
            h.finish()
        };
        let base = mask(Plane::Fill, [quantize(-0.01); 4], [0.0; 4]);
        let zero = mask(Plane::Fill, [0.0; 4], [0.0; 4]);
        assert_eq!(
            (base, hash(&base)),
            (zero, hash(&zero)),
            "quantize turns -0 into 0"
        );
        let nan = mask(Plane::Fill, [f32::NAN; 4], [0.0; 4]);
        assert_eq!(nan, nan, "a NaN key still finds its mask");
        assert_ne!(
            mask(Plane::Fill, [0.0; 4], [0.0; 4]),
            mask(Plane::Border(1), [0.0; 4], [0.0; 4])
        );
    }

    #[test]
    fn an_outer_shadow_fades_outside_the_rect_and_not_under_it() {
        let plane = Plane::Shadow {
            shape: [4.0, 2.0, 16.0, 8.0],
            radii: [0.0; 4],
            sigma: 2.0,
            inset: false,
        };
        let m = Mask {
            size: (20, 10),
            rect: [4.0, 2.0, 16.0, 8.0],
            radii: [0.0; 4],
            widths: [0.0; 4],
            plane,
        };
        assert_eq!(m.coverage(10.5, 5.5), 0.0);
        let (near, far) = (m.coverage(10.5, 1.5), m.coverage(10.5, 0.5));
        assert!(near > far && far > 0.0 && near < 1.0, "{near} {far}");
    }
}
