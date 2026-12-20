use std::f32::consts::PI;

use ember_core::ember_gfx::HemisphereLight;
use ember_mesh3d::light::{self, Cone, Kind, Light};
use ember_quad2d::texture::srgb_encode;

const MAX_REACH: f32 = 1000.0;
const MAX_TERM: f64 = 8.0;
const SAMPLES: usize = 64;
const HEADROOM: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GxLight {
    pub color: u32,
    pub angle: [f32; 3],
    pub distance: [f32; 3],
}

pub fn rgba(rgb: [f32; 3], alpha: f32) -> u32 {
    let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    byte(rgb[0]) << 24 | byte(rgb[1]) << 16 | byte(rgb[2]) << 8 | byte(alpha)
}

fn encode(x: f32) -> f32 {
    srgb_encode(x.max(0.0))
}

impl GxLight {
    pub fn new(light: &Light, scale: f32) -> Option<GxLight> {
        let peak = light.color.max_element();
        if !(peak.is_finite() && peak > 0.0 && scale.is_finite() && scale > 0.0) {
            return None;
        }
        let Kind::Local {
            range, decay, cone, ..
        } = light.kind
        else {
            return Some(GxLight {
                color: rgba(
                    (light.color * scale / PI)
                        .to_array()
                        .map(|c| encode(c) / HEADROOM),
                    1.0,
                ),
                angle: [1.0, 0.0, 0.0],
                distance: [1.0, 0.0, 0.0],
            });
        };
        if cone.is_some_and(|c| !(c.cos_outer < 1.0 && c.cos_outer > -1.0)) {
            return None;
        }
        let strength = peak * scale / PI;
        let reach = if range > 0.0 {
            range
        } else if decay > 0.0 {
            (strength * 510.0).powf(1.0 / decay).clamp(1.0, MAX_REACH)
        } else {
            MAX_REACH
        };
        let reach = if reach.is_finite() && reach > 0.0 {
            reach.min(MAX_REACH)
        } else {
            MAX_REACH
        };
        Some(GxLight {
            color: rgba(
                (light.color / peak)
                    .to_array()
                    .map(|c| encode(c) / HEADROOM),
                1.0,
            ),
            angle: cone.map_or([1.0, 0.0, 0.0], |cone| spot_fit(&cone)),
            distance: distance_fit(
                |d| encode(strength * light::attenuation(d, range, decay)),
                reach,
            )?,
        })
    }
}

fn finite<const N: usize>(values: [f32; N]) -> Option<[f32; N]> {
    values.iter().all(|v| v.is_finite()).then_some(values)
}

fn distance_fit(term: impl Fn(f32) -> f32, reach: f32) -> Option<[f32; 3]> {
    let min_k0 = 1.0 / MAX_TERM;
    let mut rows = [([0.0; 3], 0.0); SAMPLES];
    let mut n = 0;
    for i in 0..SAMPLES {
        let x = (i as f64 + 0.5) / SAMPLES as f64;
        let t = f64::from(term((f64::from(reach) * x) as f32)).min(MAX_TERM);
        if t >= 1.0 / 255.0 {
            rows[n] = ([t, t * x, t * x * x], 1.0 - t * min_k0);
            n += 1;
        }
    }
    if n == 0 {
        return None;
    }
    let [k0, k1, k2] = nonnegative_fit(&rows[..n]);
    let reach = f64::from(reach);
    finite([
        (k0 + min_k0) as f32,
        (k1 / reach) as f32,
        (k2 / (reach * reach)) as f32,
    ])
}

fn spot_fit(cone: &Cone) -> [f32; 3] {
    let (outer, inner) = (f64::from(cone.cos_outer), f64::from(cone.cos_inner));
    let h = 1.0 - outer;
    let angle = outer.acos();
    let edge = inner - outer;
    let rows: [([f64; 2], f64); SAMPLES] = std::array::from_fn(|i| {
        let c = (angle * (i as f64 + 0.5) / SAMPLES as f64).cos();
        let u = c - outer;
        let t = if edge > 0.0 {
            (u / edge).clamp(0.0, 1.0)
        } else {
            f64::from(u8::from(u >= 0.0))
        };
        (
            [u, u - u * u / (2.0 * h)],
            f64::from(encode((t * t * (3.0 - 2.0 * t)) as f32)),
        )
    });
    let [q, g] = nonnegative_fit(&rows);
    let a2 = -g / (2.0 * h);
    finite([
        (-(q + g) * outer + a2 * outer * outer) as f32,
        (q + g - 2.0 * a2 * outer) as f32,
        a2 as f32,
    ])
    .unwrap_or([1.0, 0.0, 0.0])
}

const MAX_TERMS: usize = 3;

fn nonnegative_fit<const N: usize>(rows: &[([f64; N], f64)]) -> [f64; N] {
    const { assert!(N <= MAX_TERMS) };
    let residual = |x: &[f64; N]| {
        rows.iter()
            .map(|(a, b)| (a.iter().zip(x).map(|(a, x)| a * x).sum::<f64>() - b).powi(2))
            .sum::<f64>()
    };
    let mut best = ([0.0; N], residual(&[0.0; N]));
    for free in 1..1u32 << N {
        let mut index = [0usize; MAX_TERMS];
        let mut m = 0;
        for i in (0..N).filter(|i| free & 1 << i != 0) {
            index[m] = i;
            m += 1;
        }
        let index = &index[..m];
        let mut system = [[0.0f64; MAX_TERMS + 1]; MAX_TERMS];
        for (row, &r) in system.iter_mut().zip(index) {
            for (cell, &c) in row.iter_mut().zip(index) {
                *cell = rows.iter().map(|(a, _)| a[r] * a[c]).sum();
            }
            row[m] = rows.iter().map(|(a, b)| a[r] * b).sum();
        }
        let mut solvable = true;
        for col in 0..m {
            let pivot = (col..m)
                .max_by(|&a, &b| system[a][col].abs().total_cmp(&system[b][col].abs()))
                .unwrap_or(col);
            system.swap(col, pivot);
            if system[col][col].is_nan() || system[col][col].abs() < 1e-12 {
                solvable = false;
                break;
            }
            let pivot = system[col];
            for (r, row) in system[..m].iter_mut().enumerate() {
                if r != col {
                    let f = row[col] / pivot[col];
                    for (x, p) in row[col..=m].iter_mut().zip(&pivot[col..=m]) {
                        *x -= f * p;
                    }
                }
            }
        }
        if !solvable {
            continue;
        }
        let mut x = [0.0; N];
        for (k, &i) in index.iter().enumerate() {
            x[i] = system[k][m] / system[k][k];
        }
        if x.iter().all(|&v| v.is_finite() && v >= 0.0) {
            let r = residual(&x);
            if r < best.1 {
                best = (x, r);
            }
        }
    }
    best.0
}

pub fn hemisphere_texels(h: HemisphereLight, scale: f32) -> [[u8; 4]; 16] {
    std::array::from_fn(|i| {
        let color = h.ground.lerp(h.sky, i as f32 / 15.0) * h.intensity * scale / PI;
        let [r, g, b] = color
            .to_array()
            .map(|c| (encode(c).min(1.0) * 255.0 + 0.5) as u8);
        [r, g, b, 255]
    })
}

#[cfg(test)]
mod tests {
    use ember_core::ember_gfx::{DirectionalLight, LocalLight, SpotCone, Vec3};

    use super::*;

    fn distance_term(l: &GxLight, d: f32) -> f32 {
        let [k0, k1, k2] = l.distance;
        1.0 / (k0 + k1 * d + k2 * d * d)
    }

    fn angle_term(l: &GxLight, c: f32) -> f32 {
        let [a0, a1, a2] = l.angle;
        (a0 + a1 * c + a2 * c * c).max(0.0)
    }

    #[test]
    fn directional_lights_keep_their_strength_in_the_colour() {
        let sun = light::directional(&DirectionalLight {
            direction: Vec3::NEG_Y,
            color: Vec3::new(1.0, 0.5, 0.25),
            intensity: PI,
            shadow: None,
        });
        let gx = GxLight::new(&sun, 1.0).unwrap();
        assert_eq!(
            gx,
            GxLight {
                color: rgba([1.0, 0.5, 0.25].map(|c| srgb_encode(c) / 2.0), 1.0),
                angle: [1.0, 0.0, 0.0],
                distance: [1.0, 0.0, 0.0]
            }
        );
        assert_eq!(rgba([1.0, 0.0, 0.5], 1.0), 0xff_00_80_ff);
        assert_eq!(
            GxLight::new(
                &light::local(&LocalLight {
                    intensity: 0.0,
                    ..Default::default()
                }),
                1.0
            ),
            None
        );
        let faint = LocalLight {
            intensity: 1e-4,
            decay: 0.0,
            ..Default::default()
        };
        assert_eq!(
            GxLight::new(&light::local(&faint), 1.0),
            None,
            "too faint for 8 bits"
        );
        let needle = LocalLight {
            cone: Some(SpotCone {
                direction: Vec3::NEG_Y,
                angle: 0.0,
                penumbra: 0.0,
            }),
            ..Default::default()
        };
        assert_eq!(
            GxLight::new(&light::local(&needle), 1.0),
            None,
            "a cone of no angle"
        );
    }

    #[test]
    fn non_finite_or_non_positive_inputs_give_no_light_or_finite_terms() {
        let point = light::local(&LocalLight {
            intensity: 6.0,
            range: 6.0,
            ..Default::default()
        });
        for scale in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(GxLight::new(&point, scale), None, "scale {scale}");
        }
        assert_eq!(
            GxLight::new(
                &light::local(&LocalLight {
                    intensity: f32::NAN,
                    ..Default::default()
                }),
                1.0
            ),
            None
        );
        for (range, decay) in [
            (f32::NAN, 2.0),
            (0.0, f32::NAN),
            (-3.0, -1.0),
            (f32::INFINITY, 2.0),
        ] {
            let odd = light::local(&LocalLight {
                intensity: 6.0,
                range,
                decay,
                ..Default::default()
            });
            if let Some(gx) = GxLight::new(&odd, 1.0) {
                assert!(
                    gx.distance.iter().chain(&gx.angle).all(|k| k.is_finite()),
                    "range {range}, decay {decay}: {gx:?}"
                );
            }
        }
    }

    #[test]
    fn the_distance_term_follows_the_desktop_falloff() {
        for (intensity, range) in [(6.0, 6.0), (30.0, 8.0), (1.0, 0.0), (60.0, 20.0)] {
            let point = light::local(&LocalLight {
                color: Vec3::new(1.0, 0.55, 0.2),
                intensity,
                range,
                ..Default::default()
            });
            let gx = GxLight::new(&point, 1.2).unwrap();
            assert_eq!(
                gx.color,
                rgba([1.0, 0.55, 0.2].map(|c| srgb_encode(c) / 2.0), 1.0)
            );
            let strength = intensity * 1.2 / PI;
            let reach = if range > 0.0 {
                range
            } else {
                (strength * 510.0).sqrt()
            };
            let mut worst = 0.0f32;
            for i in 1..=32 {
                let d = reach * 0.8 * i as f32 / 32.0;
                let want = encode(strength * light::attenuation(d, range, 2.0)).min(1.0);
                worst = worst.max((distance_term(&gx, d).min(1.0) - want).abs());
            }
            assert!(
                worst < 0.12,
                "intensity {intensity}, range {range}: off by {worst} ({:?})",
                gx.distance
            );
            assert!(
                distance_term(&gx, reach) < 0.3,
                "intensity {intensity}, range {range}: {} left at the range",
                distance_term(&gx, reach)
            );
            assert!(gx.distance.iter().all(|&k| k >= 0.0) && gx.distance[0] >= 0.125);
        }
    }

    #[test]
    fn spot_cones_fall_to_zero_at_the_outer_angle() {
        for (angle, penumbra) in [(0.5, 0.5), (0.22, 0.3), (1.0, 1.0), (0.8, 0.0)] {
            let spot = light::local(&LocalLight {
                cone: Some(SpotCone {
                    direction: Vec3::NEG_Y,
                    angle,
                    penumbra,
                }),
                ..Default::default()
            });
            let Kind::Local {
                cone: Some(cone), ..
            } = spot.kind
            else {
                unreachable!()
            };
            let gx = GxLight::new(&spot, 1.0).unwrap();
            let mut worst = 0.0f32;
            for i in 0..=40 {
                let theta = angle * 1.5 * i as f32 / 40.0;
                let want = encode(light::spot(theta.cos(), &cone));
                worst = worst.max((angle_term(&gx, theta.cos()) - want).abs());
            }
            assert!(
                penumbra == 0.0 || worst < 0.3,
                "angle {angle}, penumbra {penumbra}: off by {worst} ({:?})",
                gx.angle
            );
            assert!(
                angle_term(&gx, (angle * 1.01).cos()) == 0.0 && angle_term(&gx, 0.0) == 0.0,
                "dark outside the cone"
            );
            assert!(
                angle_term(&gx, 1.0) <= 1.15,
                "about as bright as the light on the axis"
            );
        }
    }

    #[test]
    fn the_hemisphere_ramp_runs_from_ground_to_sky() {
        let ramp = hemisphere_texels(
            HemisphereLight {
                sky: Vec3::ONE,
                ground: Vec3::ZERO,
                intensity: PI,
            },
            1.0,
        );
        assert_eq!((ramp[0], ramp[15]), ([0, 0, 0, 255], [255, 255, 255, 255]));
        assert!(ramp.windows(2).all(|w| w[0][0] < w[1][0]));
    }
}
