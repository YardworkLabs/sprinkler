use std::f32::consts::PI;

use ember_core::ember_gfx::{HemisphereLight, Vec3};
use ember_mesh3d::light::{self, Cone, Kind, Light};
use ember_quad2d::texture::srgb_encode;

pub const LUT_SIZE: usize = 256;

#[repr(C)]
#[derive(Clone, Debug, PartialEq)]
pub struct Lut(pub [u32; LUT_SIZE]);

#[repr(C)]
#[derive(Clone, Debug, PartialEq)]
pub struct DistanceLut {
    pub lut: Lut,
    pub bias: f32,
    pub scale: f32,
}

const MAX_REACH: f32 = 1000.0;

const FADE: f32 = 1.0 / 16.0;

fn encode(x: f32) -> f32 {
    srgb_encode(x.clamp(0.0, 1.0))
}

impl Lut {
    fn pack(values: &[f32; LUT_SIZE], steps: &[f32; LUT_SIZE]) -> Lut {
        Lut(std::array::from_fn(|i| {
            let value = (values[i].max(0.0) * 4096.0).min(4095.0) as u32;
            let step = steps[i];
            let magnitude = (step.abs() * 2048.0).min(2047.0) as u32;
            value | (u32::from(step < 0.0) << 11 | magnitude) << 12
        }))
    }

    pub fn unsigned(f: impl Fn(f32) -> f32) -> Lut {
        let at = |i: usize| f(i as f32 / LUT_SIZE as f32);
        Self::pack(
            &std::array::from_fn(at),
            &std::array::from_fn(|i| at(i + 1) - at(i)),
        )
    }

    pub fn signed(f: impl Fn(f32) -> f32) -> Lut {
        let x = |i: usize| {
            if i < 128 {
                i as f32 / 128.0
            } else {
                (i as f32 - 256.0) / 128.0
            }
        };
        Self::pack(
            &std::array::from_fn(|i| f(x(i))),
            &std::array::from_fn(|i| f(x(i) + 1.0 / 128.0) - f(x(i))),
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub color: [f32; 3],
    pub spot: Option<Lut>,
    pub distance: Option<DistanceLut>,
}

impl Slot {
    pub fn new(light: &Light, scale: f32) -> Option<Slot> {
        let peak = light.color.max_element();
        if peak <= 0.0 {
            return None;
        }
        let Kind::Local {
            range, decay, cone, ..
        } = light.kind
        else {
            return Some(Slot {
                color: (light.color * scale / PI).to_array().map(encode),
                spot: None,
                distance: None,
            });
        };
        let strength = peak * scale / PI;
        let reach = if range > 0.0 {
            range
        } else if decay > 0.0 {
            (strength * 510.0).powf(1.0 / decay).clamp(1.0, MAX_REACH)
        } else {
            MAX_REACH
        };
        let last = 1.0 - 1.0 / LUT_SIZE as f32;
        let fade = |x: f32| {
            if range > 0.0 {
                1.0
            } else {
                ((last - x) / FADE).clamp(0.0, 1.0)
            }
        };
        let lut = Lut::unsigned(|x| {
            encode(strength * light::attenuation(x * reach, range, decay)) * fade(x)
        });
        Some(Slot {
            color: (light.color / peak).to_array().map(encode),
            spot: cone.map(|cone| spot_lut(&cone)),
            distance: Some(DistanceLut {
                lut,
                bias: 0.0,
                scale: 1.0 / reach,
            }),
        })
    }
}

fn spot_lut(cone: &Cone) -> Lut {
    Lut::signed(|cos| encode(light::spot(cos, cone)))
}

pub fn specular_lut(roughness: f32) -> Lut {
    Lut::unsigned(|cos| encode(PI * light::ggx(cos, roughness) / 4.0))
}

pub fn hemisphere_texels(hemisphere: Option<HemisphereLight>, scale: f32) -> [[u8; 4]; 16] {
    std::array::from_fn(|i| {
        let color = hemisphere.map_or(Vec3::ZERO, |h| {
            h.ground.lerp(h.sky, i as f32 / 15.0) * h.intensity * scale / PI
        });
        let [r, g, b] = color.to_array().map(|c| (encode(c) * 255.0 + 0.5) as u8);
        [r, g, b, 255]
    })
}

#[cfg(test)]
mod tests {
    use ember_core::ember_gfx::{DirectionalLight, LocalLight, SpotCone};

    use super::*;

    fn value(lut: &Lut, i: usize) -> f32 {
        (lut.0[i] & 0xfff) as f32 / 4096.0
    }

    fn step(lut: &Lut, i: usize) -> f32 {
        let s = lut.0[i] >> 12;
        let magnitude = (s & 0x7ff) as f32 / 2048.0;
        if s & 0x800 != 0 {
            -magnitude
        } else {
            magnitude
        }
    }

    #[test]
    fn tables_pack_as_citro3d_does() {
        let ramp = Lut::unsigned(|x| x);
        assert_eq!((value(&ramp, 0), value(&ramp, 128)), (0.0, 0.5));
        assert_eq!(step(&ramp, 7), 1.0 / 256.0);
        let lut = Lut::signed(|x| x.max(0.0));
        assert_eq!((value(&lut, 64), value(&lut, 192)), (0.5, 0.0));
        assert_eq!(step(&lut, 255), 0.0, "-1/128 steps to 0");
        assert_eq!(step(&lut, 127), 1.0 / 128.0, "127/128 steps to 1");
        let falling = Lut::unsigned(|x| 1.0 - x);
        assert_eq!(step(&falling, 0), -1.0 / 256.0);
        assert_eq!(
            value(&Lut::unsigned(|_| 2.0), 3),
            4095.0 / 4096.0,
            "clipped below 1"
        );
    }

    #[test]
    fn local_lights_keep_their_strength_in_the_distance_table() {
        let point = light::local(&LocalLight {
            color: Vec3::new(1.0, 0.5, 0.0),
            intensity: 8.0,
            range: 4.0,
            ..Default::default()
        });
        let slot = Slot::new(&point, 1.0).unwrap();
        assert_eq!(slot.color, [1.0, 0.5, 0.0].map(srgb_encode));
        let table = slot.distance.unwrap();
        assert_eq!((table.bias, table.scale), (0.0, 0.25));
        let at = |d: f32| value(&table.lut, (d * 64.0) as usize);
        assert!(
            (at(2.0) - encode(8.0 / PI / 4.0 * (1.0f32 - 1.0 / 16.0).powi(2))).abs() < 1e-3,
            "{}",
            at(2.0)
        );
        assert!(at(0.5) > 0.99, "clipped near the light");
        assert_eq!(slot.spot, None);

        let spot = light::local(&LocalLight {
            cone: Some(SpotCone {
                direction: Vec3::NEG_Y,
                angle: 1.0,
                penumbra: 1.0,
            }),
            ..Default::default()
        });
        let table = Slot::new(&spot, 1.0).unwrap().spot.unwrap();
        assert_eq!(
            (
                value(&table, 127) > 0.99,
                value(&table, 0),
                value(&table, 128)
            ),
            (true, 0.0, 0.0)
        );
        let unbounded = Slot::new(
            &light::local(&LocalLight {
                intensity: 10.0,
                ..Default::default()
            }),
            1.0,
        )
        .unwrap()
        .distance
        .unwrap();
        assert!((1.0 / unbounded.scale - (10.0 / PI * 510.0f32).sqrt()).abs() < 1e-2);
        assert!(value(&unbounded.lut, 200) > 0.0);
        assert_eq!(
            (value(&unbounded.lut, 255), step(&unbounded.lut, 255)),
            (0.0, 0.0),
            "nothing past its reach"
        );
        assert_eq!(
            Slot::new(
                &light::local(&LocalLight {
                    intensity: 0.0,
                    ..Default::default()
                }),
                1.0
            ),
            None
        );
    }

    #[test]
    fn directional_lights_keep_their_strength_in_the_register() {
        let sun = light::directional(&DirectionalLight {
            direction: Vec3::NEG_Y,
            color: Vec3::new(1.0, 0.5, 0.25),
            intensity: PI,
            shadow: None,
        });
        assert_eq!(
            Slot::new(&sun, 1.0).unwrap(),
            Slot {
                color: [1.0, 0.5, 0.25].map(srgb_encode),
                spot: None,
                distance: None
            }
        );
    }

    #[test]
    fn the_hemisphere_ramp_and_specular_tables_are_encoded() {
        let sky = hemisphere_texels(
            Some(HemisphereLight {
                sky: Vec3::ONE,
                ground: Vec3::ZERO,
                intensity: PI,
            }),
            1.0,
        );
        assert_eq!((sky[0], sky[15]), ([0, 0, 0, 255], [255, 255, 255, 255]));
        assert!(specular_lut(0.5).0.iter().all(|e| e & 0xfff > 0));
    }
}
