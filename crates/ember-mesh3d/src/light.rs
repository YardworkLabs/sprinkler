use ember_gfx::{
    DirectionalLight, HemisphereLight, LocalLight, Mat3, RenderSettings, ToneMapping, Vec3,
};

use crate::scene::Frustum;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Directional {
        to_light: Vec3,
    },
    Local {
        position: Vec3,
        range: f32,
        decay: f32,
        cone: Option<Cone>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cone {
    pub axis: Vec3,
    pub cos_outer: f32,
    pub cos_inner: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub kind: Kind,
    pub color: Vec3,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lights {
    pub lights: Vec<Light>,
    pub hemisphere: Option<HemisphereLight>,
    pub dropped: usize,
}

pub fn attenuation(distance: f32, range: f32, decay: f32) -> f32 {
    let mut falloff = 1.0 / distance.powf(decay).max(0.01);
    if range > 0.0 {
        let r = distance / range;
        let window = (1.0 - r * r * r * r).clamp(0.0, 1.0);
        falloff *= window * window;
    }
    falloff
}

pub fn spot(cos: f32, cone: &Cone) -> f32 {
    let t = ((cos - cone.cos_outer) / (cone.cos_inner - cone.cos_outer)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn ggx(cos: f32, roughness: f32) -> f32 {
    let alpha = (roughness * roughness).max(1e-3);
    let a2 = alpha * alpha;
    let d = cos * cos * (a2 - 1.0) + 1.0;
    a2 / (std::f32::consts::PI * d * d)
}

pub fn exposure_scale(settings: &RenderSettings) -> f32 {
    match settings.tone_mapping {
        ToneMapping::None => 1.0,
        ToneMapping::AcesFilmic => aces_fit(0.18 * exposure(settings) / 0.6).max(0.0) / 0.18,
        ToneMapping::PbrNeutral | ToneMapping::AgX => exposure(settings),
    }
}

pub fn tone_map(color: Vec3, settings: &RenderSettings) -> Vec3 {
    match settings.tone_mapping {
        ToneMapping::None => color,
        ToneMapping::AcesFilmic => {
            let input = Mat3::from_cols(
                Vec3::new(0.59719, 0.07600, 0.02840),
                Vec3::new(0.35458, 0.90834, 0.13383),
                Vec3::new(0.04823, 0.01566, 0.83777),
            );
            let output = Mat3::from_cols(
                Vec3::new(1.60475, -0.10208, -0.00327),
                Vec3::new(-0.53108, 1.10813, -0.07276),
                Vec3::new(-0.07367, -0.00605, 1.07602),
            );
            (output * (input * (color * (exposure(settings) / 0.6))).map(aces_fit))
                .clamp(Vec3::ZERO, Vec3::ONE)
        }
        ToneMapping::PbrNeutral | ToneMapping::AgX => {
            (color.max(Vec3::ZERO) * exposure(settings)).clamp(Vec3::ZERO, Vec3::ONE)
        }
    }
}

fn exposure(settings: &RenderSettings) -> f32 {
    if settings.exposure.is_finite() {
        settings.exposure.max(0.0)
    } else {
        1.0
    }
}

fn aces_fit(v: f32) -> f32 {
    (v * (v + 0.024_578_6) - 0.000_090_537) / (v * (0.983_729 * v + 0.432_951) + 0.238_081)
}

pub fn directional(l: &DirectionalLight) -> Light {
    Light {
        kind: Kind::Directional {
            to_light: -l.direction.try_normalize().unwrap_or(Vec3::NEG_Y),
        },
        color: l.color * l.intensity,
    }
}

pub fn local(l: &LocalLight) -> Light {
    let range = if l.range.is_finite() {
        l.range.max(0.0)
    } else {
        0.0
    };
    let decay = if l.decay.is_finite() {
        l.decay.max(0.0)
    } else {
        2.0
    };
    let cone = l.cone.map(|c| {
        let angle = if c.angle.is_finite() {
            c.angle.clamp(0.0, std::f32::consts::FRAC_PI_2)
        } else {
            std::f32::consts::FRAC_PI_3
        };
        let penumbra = if c.penumbra.is_finite() {
            c.penumbra.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cos_outer = angle.cos();
        Cone {
            axis: c.direction.try_normalize().unwrap_or(Vec3::NEG_Y),
            cos_outer,
            cos_inner: (angle * (1.0 - penumbra)).cos().max(cos_outer + 1e-5),
        }
    });
    Light {
        kind: Kind::Local {
            position: l.position,
            range,
            decay,
            cone,
        },
        color: l.color * l.intensity,
    }
}

fn shines(color: Vec3, intensity: f32) -> bool {
    color.is_finite() && intensity.is_finite() && intensity > 0.0 && color.max_element() > 0.0
}

pub fn select(
    settings: &RenderSettings,
    frustum: &Frustum,
    eye: Vec3,
    slots: usize,
    out: &mut Lights,
) {
    out.lights.clear();
    out.hemisphere = settings.hemisphere;
    let mut directional_count = 0;
    for l in settings
        .directional
        .iter()
        .filter(|l| shines(l.color, l.intensity))
    {
        directional_count += 1;
        if out.lights.len() < slots {
            out.lights.push(directional(l));
        }
    }
    let first_local = out.lights.len();
    out.lights.extend(
        settings
            .local
            .iter()
            .filter(|l| {
                shines(l.color, l.intensity)
                    && l.position.is_finite()
                    && (l.range <= 0.0
                        || !l.range.is_finite()
                        || frustum.sees_sphere(l.position, l.range))
            })
            .map(local),
    );
    let rank = |l: &Light| match l.kind {
        Kind::Local {
            position, decay, ..
        } => (
            l.color.max_element() * attenuation(position.distance(eye), 0.0, decay),
            position,
        ),
        Kind::Directional { .. } => (f32::INFINITY, Vec3::ZERO),
    };
    out.lights[first_local..].sort_unstable_by(|a, b| {
        let ((brightness_a, at_a), (brightness_b, at_b)) = (rank(a), rank(b));
        brightness_b
            .total_cmp(&brightness_a)
            .then(at_a.x.total_cmp(&at_b.x))
            .then(at_a.y.total_cmp(&at_b.y))
            .then(at_a.z.total_cmp(&at_b.z))
    });
    out.dropped = directional_count - first_local + out.lights.len().saturating_sub(slots);
    out.lights.truncate(slots);
}

#[cfg(test)]
mod tests {
    use ember_gfx::{Mat4, SpotCone};

    use super::*;

    fn frustum() -> Frustum {
        let view = Mat4::IDENTITY;
        let projection = ember_gfx::Projection::Perspective {
            fov_y: 1.0,
            near: 0.1,
            far: 100.0,
        }
        .matrix(1.5);
        Frustum::new(projection * view)
    }

    fn point(x: f32, z: f32, intensity: f32, range: f32) -> LocalLight {
        LocalLight {
            position: Vec3::new(x, 0.0, z),
            intensity,
            range,
            ..Default::default()
        }
    }

    #[test]
    fn falloff_and_cone_match_the_desktop_shader() {
        assert_eq!(attenuation(2.0, 0.0, 2.0), 0.25);
        assert_eq!(attenuation(0.0, 0.0, 2.0), 100.0, "clamped near the light");
        assert_eq!(attenuation(4.0, 4.0, 2.0), 0.0);
        assert!((attenuation(2.0, 4.0, 2.0) - 0.25 * (1.0f32 - 1.0 / 16.0).powi(2)).abs() < 1e-6);
        let light = local(&LocalLight {
            cone: Some(SpotCone {
                direction: Vec3::new(0.0, -2.0, 0.0),
                angle: 0.5,
                penumbra: 0.5,
            }),
            ..Default::default()
        });
        let Kind::Local {
            cone: Some(cone), ..
        } = light.kind
        else {
            panic!()
        };
        assert_eq!(
            (cone.axis, cone.cos_outer, cone.cos_inner),
            (Vec3::NEG_Y, 0.5f32.cos(), 0.25f32.cos())
        );
        assert_eq!(
            (
                spot(1.0, &cone),
                spot(0.5f32.cos(), &cone),
                spot(0.0, &cone)
            ),
            (1.0, 0.0, 0.0)
        );
        assert!((spot((0.5f32.cos() + 0.25f32.cos()) / 2.0, &cone) - 0.5).abs() < 1e-5);
        assert!(ggx(1.0, 0.3) > ggx(0.9, 0.3) && ggx(1.0, 0.3) > ggx(1.0, 0.8));
    }

    #[test]
    fn ggx_has_the_desktop_values() {
        use std::f32::consts::PI;
        let near = |a: f32, b: f32| (a - b).abs() <= 1e-4 * b.abs().max(1.0);
        assert!(near(ggx(1.0, 1.0), 1.0 / PI), "rough: flat at 1/pi");
        assert!(near(ggx(0.0, 1.0), 1.0 / PI));
        assert!(
            near(ggx(1.0, 0.5), 1.0 / (PI * 0.0625)),
            "alpha 0.25 peaks at 1/(pi alpha^2)"
        );
        assert!(near(ggx(0.0, 0.5), 0.0625 / PI));
        assert!(near(
            ggx(0.5, 0.5),
            0.0625 / (PI * (0.25 * (0.0625 - 1.0) + 1.0f32).powi(2))
        ));
        assert_eq!(ggx(1.0, 0.0), ggx(1.0, 0.01), "alpha is at least 1e-3");
    }

    #[test]
    fn the_gain_matches_aces_at_mid_grey() {
        let mut settings = RenderSettings::default();
        assert!(
            (exposure_scale(&settings) - 1.184).abs() < 1e-3,
            "{}",
            exposure_scale(&settings)
        );
        settings.tone_mapping = ToneMapping::AgX;
        settings.exposure = 2.0;
        assert_eq!(exposure_scale(&settings), 2.0);
        settings.tone_mapping = ToneMapping::None;
        assert_eq!(exposure_scale(&settings), 1.0);
    }

    #[test]
    fn tone_mapping_follows_the_desktop() {
        let mut settings = RenderSettings::default();
        let green = tone_map(Vec3::new(0.1, 0.6, 0.2), &settings);
        assert!(
            green.abs_diff_eq(Vec3::new(0.228, 0.620, 0.292), 2e-3),
            "{green}"
        );
        let grey = tone_map(Vec3::splat(0.18), &settings);
        assert!(
            grey.abs_diff_eq(Vec3::splat(0.18 * exposure_scale(&settings)), 1e-3),
            "{grey}"
        );
        settings.tone_mapping = ToneMapping::None;
        settings.exposure = 2.0;
        assert_eq!(tone_map(Vec3::splat(0.5), &settings), Vec3::splat(0.5));
    }

    #[test]
    fn neutral_and_agx_stay_in_the_displayable_range() {
        for tone_mapping in [ToneMapping::PbrNeutral, ToneMapping::AgX] {
            let settings = RenderSettings {
                tone_mapping,
                exposure: 2.0,
                ..Default::default()
            };
            assert_eq!(
                tone_map(Vec3::new(0.25, -1.0, 4.0), &settings),
                Vec3::new(0.5, 0.0, 1.0),
                "{tone_mapping:?}"
            );
            assert_eq!(
                tone_map(
                    Vec3::new(f32::NAN, f32::INFINITY, f32::NEG_INFINITY),
                    &settings
                ),
                Vec3::new(0.0, 1.0, 0.0),
                "{tone_mapping:?}"
            );
            let dark = RenderSettings {
                exposure: 0.0,
                ..settings
            };
            assert_eq!(
                tone_map(Vec3::new(f32::INFINITY, 1.0, 0.0), &dark),
                Vec3::ZERO,
                "{tone_mapping:?}"
            );
        }
    }

    #[test]
    fn bad_ranges_and_decays_are_sanitized_as_on_the_desktop() {
        let light = |range: f32, decay: f32| match local(&LocalLight {
            range,
            decay,
            ..Default::default()
        })
        .kind
        {
            Kind::Local { range, decay, .. } => (range, decay),
            Kind::Directional { .. } => unreachable!(),
        };
        assert_eq!(light(f32::NAN, f32::NAN), (0.0, 2.0));
        assert_eq!(light(f32::INFINITY, f32::INFINITY), (0.0, 2.0));
        assert_eq!(light(-3.0, -1.0), (0.0, 0.0));
        assert_eq!(light(5.0, 1.5), (5.0, 1.5));
    }

    #[test]
    fn directional_lights_come_first_and_local_ones_by_brightness_at_the_eye() {
        let mut settings = RenderSettings::default();
        settings.directional.push(DirectionalLight {
            direction: Vec3::NEG_Y,
            color: Vec3::ONE,
            intensity: 2.0,
            shadow: None,
        });
        settings.local = vec![
            point(0.0, -20.0, 1.0, 0.0),
            point(0.0, -2.0, 1.0, 0.0),
            point(0.0, 30.0, 5.0, 3.0),
            point(1.0, -5.0, 0.0, 0.0),
            point(0.0, -10.0, 1.0, 0.0),
        ];
        let mut lights = Lights::default();
        select(&settings, &frustum(), Vec3::ZERO, 3, &mut lights);
        let kinds: Vec<_> = lights.lights.iter().map(|l| l.kind).collect();
        assert_eq!(kinds[0], Kind::Directional { to_light: Vec3::Y });
        assert_eq!(lights.lights[0].color, Vec3::splat(2.0));
        let z = |k: &Kind| {
            if let Kind::Local { position, .. } = k {
                position.z
            } else {
                f32::NAN
            }
        };
        assert_eq!(
            (z(&kinds[1]), z(&kinds[2])),
            (-2.0, -10.0),
            "the light behind the camera is out of reach, the dark one is skipped"
        );
        assert_eq!(lights.dropped, 1);
    }

    #[test]
    fn extra_directional_lights_are_dropped_and_dark_or_broken_lights_take_no_slot() {
        let sun = |intensity: f32| DirectionalLight {
            direction: Vec3::NEG_Y,
            color: Vec3::ONE,
            intensity,
            shadow: None,
        };
        let lit = point(0.0, -2.0, 1.0, 0.0);
        let settings = RenderSettings {
            directional: vec![sun(1.0), sun(0.0), sun(2.0), sun(f32::NAN), sun(3.0)],
            local: vec![
                lit,
                LocalLight {
                    color: Vec3::ZERO,
                    ..lit
                },
                LocalLight {
                    position: Vec3::NAN,
                    ..lit
                },
                LocalLight {
                    color: Vec3::new(f32::INFINITY, 0.0, 0.0),
                    ..lit
                },
            ],
            ..Default::default()
        };
        let mut lights = Lights::default();
        select(&settings, &frustum(), Vec3::ZERO, 2, &mut lights);
        assert_eq!(
            lights.lights.iter().map(|l| l.color.x).collect::<Vec<_>>(),
            [1.0, 2.0]
        );
        assert_eq!(
            lights.dropped, 2,
            "the third sun and the one good local light"
        );
    }

    #[test]
    fn selecting_again_reuses_the_light_list() {
        let settings = RenderSettings {
            local: (0..32)
                .map(|i| point(0.0, -2.0 - i as f32, 1.0, 0.0))
                .collect(),
            ..Default::default()
        };
        let mut lights = Lights::default();
        select(&settings, &frustum(), Vec3::ZERO, 4, &mut lights);
        let (buffer, capacity) = (lights.lights.as_ptr(), lights.lights.capacity());
        select(&settings, &frustum(), Vec3::ZERO, 4, &mut lights);
        assert_eq!(
            (lights.lights.as_ptr(), lights.lights.capacity()),
            (buffer, capacity)
        );
        let z = |l: &Light| {
            if let Kind::Local { position, .. } = l.kind {
                position.z
            } else {
                f32::NAN
            }
        };
        assert_eq!(
            lights.lights.iter().map(z).collect::<Vec<_>>(),
            [-2.0, -3.0, -4.0, -5.0]
        );
        assert_eq!(lights.dropped, 28);
    }
}
