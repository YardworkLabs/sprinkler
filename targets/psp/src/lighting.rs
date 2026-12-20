use std::f32::consts::PI;

use ember_core::ember_gfx::mips::srgb_to_linear;
use ember_core::ember_gfx::{HemisphereLight, Vec3};
use ember_mesh3d::light::{self, Cone, Kind, Light};
use ember_mesh3d::scene::Surface;
use ember_quad2d::texture::srgb_encode;

pub const SLOTS: usize = 4;

const MAX_REACH: f32 = 1000.0;

const SAMPLES: usize = 64;

const MAX_SHININESS: f32 = 4096.0;

const DIFFUSE_POWER: f32 = 0.45;

const FAINT: u32 = 8;

fn encode(x: f32) -> f32 {
    srgb_encode(x.clamp(0.0, 1.0))
}

pub fn pack(c: Vec3) -> u32 {
    let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    byte(c.x) | byte(c.y) << 8 | byte(c.z) << 16
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub color: Vec3,
    pub attenuation: [f32; 3],
    pub spot: Option<(f32, f32)>,
}

impl Fit {
    pub fn new(light: &Light, scale: f32) -> Option<Fit> {
        let peak = light.color.max_element();
        if peak <= 0.0 {
            return None;
        }
        let Kind::Local {
            range, decay, cone, ..
        } = light.kind
        else {
            return Some(Fit {
                color: (light.color * scale / PI).map(encode),
                attenuation: [0.0; 3],
                spot: None,
            });
        };
        Some(Fit {
            color: (light.color / peak).map(encode),
            attenuation: attenuation(peak * scale / PI, range, decay),
            spot: cone.map(|c| spot(&c)),
        })
    }
}

pub fn attenuation(strength: f32, range: f32, decay: f32) -> [f32; 3] {
    let reach = if range > 0.0 {
        range
    } else if decay > 0.0 {
        (strength * 510.0).powf(1.0 / decay).clamp(1.0, MAX_REACH)
    } else {
        MAX_REACH
    };
    let at = |x: f32| strength * light::attenuation(x * reach, range, decay);
    let xs = (0..SAMPLES).map(|i| (i as f32 + 0.5) / SAMPLES as f32);
    let mut buffer = [(0.0f32, 0.0f32, 0.0f32); SAMPLES + 1];
    let mut len = 0;
    for sample in xs
        .clone()
        .map(|x| (x, encode(at(x))))
        .filter(|&(_, t)| t < 1.0 && t > 1.0 / 256.0)
        .map(|(x, t)| (x, 1.0 / t, t * t))
    {
        buffer[len] = sample;
        len += 1;
    }
    if len == 0 {
        let mean = xs.map(|x| encode(at(x))).sum::<f32>() / SAMPLES as f32;
        return [1.0 / mean.max(1.0 / 256.0), 0.0, 0.0];
    }
    if let Some(edge) = xs.rev().find(|&x| at(x) >= 1.0) {
        buffer[len] = (edge, 1.0, SAMPLES as f32);
        len += 1;
    }
    let samples = &buffer[..len];
    let mut best: Option<([f32; 3], f32)> = None;
    for terms in 1..8u8 {
        let Some(k) = fit_terms(samples, terms) else {
            continue;
        };
        if k.iter().any(|&k| k < 0.0) {
            continue;
        }
        let error: f32 = samples
            .iter()
            .map(|&(x, p, w)| w * (k[0] + k[1] * x + k[2] * x * x - p).powi(2))
            .sum();
        if best.is_none_or(|(_, e)| error < e) {
            best = Some((k, error));
        }
    }
    let [k0, k1, k2] = best.map_or([1.0, 0.0, 0.0], |(k, _)| k);
    [k0, k1 / reach, k2 / (reach * reach)]
}

fn fit_terms(samples: &[(f32, f32, f32)], terms: u8) -> Option<[f32; 3]> {
    let mut all = [0usize; 3];
    let mut n = 0;
    for i in (0..3).filter(|i| terms >> i & 1 != 0) {
        all[n] = i;
        n += 1;
    }
    let used = &all[..n];
    let mut m = [[0.0f32; 4]; 3];
    for &(x, p, w) in samples {
        let f = [1.0, x, x * x];
        for (r, &i) in used.iter().enumerate() {
            for (c, &j) in used.iter().enumerate() {
                m[r][c] += w * f[i] * f[j];
            }
            m[r][3] += w * f[i] * p;
        }
    }
    for col in 0..n {
        let pivot = (col..n).max_by(|&a, &b| m[a][col].abs().total_cmp(&m[b][col].abs()))?;
        if m[pivot][col].abs() < 1e-12 {
            return None;
        }
        m.swap(col, pivot);
        let lead = m[col];
        for (r, row) in m.iter_mut().enumerate().take(n) {
            if r != col {
                let f = row[col] / lead[col];
                for (v, l) in row.iter_mut().zip(lead).skip(col) {
                    *v -= f * l;
                }
            }
        }
    }
    let mut k = [0.0; 3];
    for (r, &i) in used.iter().enumerate() {
        k[i] = m[r][3] / m[r][r];
    }
    Some(k)
}

pub fn spot(cone: &Cone) -> (f32, f32) {
    let falloff = |cos: f32| encode(light::spot(cos, cone));
    let half = bisect(cone.cos_outer, cone.cos_inner, |cos| falloff(cos) >= 0.5);
    let exponent = if half <= 0.0 {
        0.0
    } else {
        (0.5f32.ln() / half.min(1.0 - 1e-6).ln()).min(MAX_SHININESS)
    };
    (exponent, cone.cos_outer)
}

pub fn specular(roughness: f32) -> (f32, f32) {
    let term = |cos: f32| encode(PI * light::ggx(cos, roughness) / 4.0);
    let peak = term(1.0);
    if term(0.0) >= peak / 2.0 {
        return (peak, 0.0);
    }
    let half = bisect(0.0, 1.0, |cos| term(cos) >= peak / 2.0);
    (
        peak,
        (0.5f32.ln() / half.min(1.0 - 1e-6).ln()).min(MAX_SHININESS),
    )
}

fn bisect(mut lo: f32, mut hi: f32, above: impl Fn(f32) -> bool) -> f32 {
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        if above(mid) { hi = mid } else { lo = mid }
    }
    0.5 * (lo + hi)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hemisphere {
    pub flat: Vec3,
    pub ambient: Vec3,
    pub light: Vec3,
    pub from_sky: bool,
}

pub fn hemisphere(hemisphere: Option<HemisphereLight>, scale: f32) -> Hemisphere {
    let Some(h) = hemisphere else {
        return Hemisphere::default();
    };
    let luma = |c: Vec3| c.dot(Vec3::new(0.2126, 0.7152, 0.0722));
    let from_sky = luma(h.sky) >= luma(h.ground);
    const STEPS: usize = 33;
    let samples = (0..STEPS).map(|i| {
        let y = 2.0 * i as f32 / (STEPS - 1) as f32 - 1.0;
        let target = (h.ground.lerp(h.sky, 0.5 + 0.5 * y) * h.intensity * scale / PI).map(encode);
        ((if from_sky { y } else { -y }).max(0.0), target)
    });
    let n = STEPS as f32;
    let (mut sf, mut sff, mut st, mut sft) = (0.0, 0.0, Vec3::ZERO, Vec3::ZERO);
    for (f, t) in samples {
        sf += f;
        sff += f * f;
        st += t;
        sft += f * t;
    }
    let flat = st / n;
    let det = n * sff - sf * sf;
    let light = ((n * sft - sf * st) / det).max(Vec3::ZERO);
    let ambient = (st - light * sf) / n;
    Hemisphere {
        flat,
        ambient,
        light,
        from_sky,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Colors {
    pub ambient: u32,
    pub emissive: u32,
    pub diffuse: [u32; SLOTS],
    pub specular: [u32; SLOTS],
    pub shininess: f32,
    pub lights: u8,
    pub powered: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlotColor {
    pub color: Vec3,
    pub specular: bool,
    pub everywhere: bool,
}

pub fn colors(
    s: &Surface,
    slots: &[SlotColor],
    ambient: Vec3,
    scale: f32,
    specular: (f32, f32),
) -> Colors {
    let rgb = s.color.truncate();
    let alpha = (s.color.w.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    let emissive = pack((s.emissive * scale).map(encode));
    if !s.lit {
        return Colors {
            ambient: pack(rgb.map(encode)) | alpha << 24,
            emissive,
            ..Colors::default()
        };
    }
    let metallic = s.metallic.clamp(0.0, 1.0);
    let albedo = (rgb * (1.0 - metallic)).map(encode);
    let (peak, shininess) = specular;
    let highlight = Vec3::splat(0.04).lerp(rgb, metallic).map(encode) * peak;
    let slots = &slots[..slots.len().min(SLOTS)];
    let linear = |c: Vec3| c.map(srgb_to_linear);
    let mut base = ambient * albedo;
    let mut base_linear = linear(base);
    for slot in slots.iter().filter(|slot| slot.everywhere) {
        base += slot.color * albedo;
        base_linear += linear(slot.color * albedo);
    }
    let sum = base_linear.map(encode);
    let gain = Vec3::select(
        base.cmpgt(Vec3::ZERO),
        (sum / base).min(Vec3::ONE),
        Vec3::ONE,
    );
    let on_top = |term: Vec3| (base_linear + linear(term)).map(encode) - sum;
    let mut c = Colors {
        ambient: pack(ambient * albedo * gain) | alpha << 24,
        emissive,
        shininess,
        ..Colors::default()
    };
    for (i, slot) in slots.iter().enumerate() {
        let diffuse = slot.color * albedo;
        c.diffuse[i] = pack(if slot.everywhere {
            diffuse * gain
        } else {
            on_top(diffuse)
        });
        c.specular[i] = if slot.specular {
            pack(on_top(slot.color * highlight))
        } else {
            0
        };
        c.lights |= 1 << i;
    }
    if c.specular
        .iter()
        .all(|&s| (0..3).all(|i| (s >> (8 * i)) & 0xff <= FAINT))
    {
        c = Colors {
            shininess: DIFFUSE_POWER,
            specular: [0; SLOTS],
            powered: true,
            ..c
        };
    }
    c
}

#[cfg(test)]
mod tests {
    use ember_core::ember_gfx::{DirectionalLight, LocalLight, Mat4, MaterialData, SpotCone, Vec4};
    use ember_core::ember_gfx::{Draw, MaterialId, MeshId};

    use super::*;

    fn ge(k: [f32; 3], d: f32) -> f32 {
        let den = k[0] + k[1] * d + k[2] * d * d;
        if den > 0.0 { (1.0 / den).min(1.0) } else { 0.0 }
    }

    #[test]
    fn the_attenuation_follows_the_encoded_falloff() {
        let k = attenuation(2.0, 0.0, 2.0);
        assert!(k.iter().all(|&k| k >= 0.0), "{k:?}");
        for d in [1.0, 2.0, 4.0, 8.0, 16.0] {
            let want = encode(2.0 * light::attenuation(d, 0.0, 2.0));
            assert!(
                (ge(k, d) - want).abs() < 0.05,
                "at {d}: {} against {want}",
                ge(k, d)
            );
        }
        assert_eq!(ge(k, 0.5), 1.0, "clipped near the light");
        let k = attenuation(2.25, 6.0, 2.0);
        for d in [2.0, 3.0, 4.0] {
            let want = encode(2.25 * light::attenuation(d, 6.0, 2.0));
            assert!(
                (ge(k, d) - want).abs() < 0.08,
                "at {d}: {} against {want}",
                ge(k, d)
            );
        }
        assert!(ge(k, 8.0) < 0.25);
        let k = attenuation(0.25, 0.0, 0.0);
        assert!(
            (ge(k, 3.0) - encode(0.25)).abs() < 1e-3 && (ge(k, 300.0) - encode(0.25)).abs() < 1e-3,
            "{k:?}"
        );
        assert_eq!(ge(attenuation(10.0, 0.0, 0.0), 50.0), 1.0, "always clipped");
    }

    #[test]
    fn spots_cut_off_at_the_outer_cone_and_are_half_where_the_desktop_is() {
        let cone = Cone {
            axis: Vec3::NEG_Y,
            cos_outer: 0.5f32.cos(),
            cos_inner: 0.25f32.cos(),
        };
        let (exponent, cutoff) = spot(&cone);
        assert_eq!(cutoff, cone.cos_outer);
        let half = bisect(cone.cos_outer, cone.cos_inner, |c| {
            encode(light::spot(c, &cone)) >= 0.5
        });
        assert!((half.powf(exponent) - 0.5).abs() < 1e-3);
        assert!(
            1.0f32.powf(exponent) == 1.0 && cone.cos_inner.powf(exponent) > 0.7,
            "{exponent}"
        );
    }

    #[test]
    fn the_specular_power_narrows_with_smoothness() {
        let (rough_peak, rough) = specular(1.0);
        assert_eq!(rough, 0.0, "flat at roughness 1");
        assert!((rough_peak - encode(0.25)).abs() < 1e-4);
        let (peak, shiny) = specular(0.4);
        let (_, shinier) = specular(0.2);
        assert!(peak > 0.999, "a smooth highlight clips");
        assert!(shiny > 1.0 && shinier > shiny, "{shiny} {shinier}");
        assert!(specular(0.0).1 <= MAX_SHININESS);
    }

    #[test]
    fn the_hemisphere_splits_into_an_ambient_and_a_light_from_the_brighter_side() {
        let h = hemisphere(
            Some(HemisphereLight {
                sky: Vec3::new(0.4, 0.5, 0.7),
                ground: Vec3::new(0.1, 0.08, 0.05),
                intensity: 0.5,
            }),
            1.0,
        );
        assert!(h.from_sky);
        let want = |y: f32| {
            (Vec3::new(0.1, 0.08, 0.05).lerp(Vec3::new(0.4, 0.5, 0.7), 0.5 + 0.5 * y) * 0.5 / PI)
                .map(encode)
        };
        let got = |y: f32| h.ambient + h.light * y.max(0.0);
        assert!(
            (got(1.0) - want(1.0)).abs().max_element() < 0.05,
            "{} against {}",
            got(1.0),
            want(1.0)
        );
        let error = |f: &dyn Fn(f32) -> Vec3| {
            (0..33)
                .map(|i| (f(i as f32 / 16.0 - 1.0) - want(i as f32 / 16.0 - 1.0)).length_squared())
                .sum::<f32>()
        };
        assert!(
            error(&got) < error(&|_| h.flat) / 3.0,
            "the light fits better than the flat ambient"
        );
        let mean = (0..33).map(|i| want(i as f32 / 16.0 - 1.0)).sum::<Vec3>() / 33.0;
        assert!(
            (h.flat - mean).abs().max_element() < 1e-5,
            "the average over the directions"
        );
        let ground = hemisphere(
            Some(HemisphereLight {
                sky: Vec3::ZERO,
                ground: Vec3::ONE,
                intensity: PI,
            }),
            1.0,
        );
        assert!(!ground.from_sky && ground.light.min_element() > 0.0);
        assert_eq!(hemisphere(None, 1.0), Hemisphere::default());
    }

    #[test]
    fn lights_keep_their_strength_where_the_ge_lets_them() {
        let sun = light::directional(&DirectionalLight {
            direction: Vec3::NEG_Y,
            color: Vec3::new(1.0, 0.5, 0.25),
            intensity: PI,
            shadow: None,
        });
        assert_eq!(
            Fit::new(&sun, 1.0).unwrap(),
            Fit {
                color: Vec3::new(1.0, 0.5, 0.25).map(encode),
                attenuation: [0.0; 3],
                spot: None
            }
        );
        let lamp = light::local(&LocalLight {
            color: Vec3::new(1.0, 0.5, 0.0),
            intensity: 8.0,
            range: 4.0,
            cone: Some(SpotCone {
                direction: Vec3::NEG_Y,
                angle: 0.5,
                penumbra: 0.5,
            }),
            ..Default::default()
        });
        let fit = Fit::new(&lamp, 1.0).unwrap();
        assert_eq!(
            fit.color,
            Vec3::new(1.0, 0.5, 0.0).map(encode),
            "the strength is in the attenuation"
        );
        assert!(fit.spot.is_some() && ge(fit.attenuation, 0.5) == 1.0);
        assert_eq!(
            Fit::new(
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
    fn draws_fold_their_colours_into_the_registers() {
        let draw = Draw::new(MeshId::NULL, MaterialId::NULL, Mat4::IDENTITY);
        let material = MaterialData {
            base_color: Vec4::new(1.0, 0.5, 0.0, 0.5),
            metallic: 0.0,
            roughness: 0.5,
            ..Default::default()
        };
        let surface = Surface::new(&material, &draw);
        let sun = SlotColor {
            color: Vec3::ONE,
            specular: true,
            everywhere: true,
        };
        let c = colors(&surface, &[sun], Vec3::ZERO, 1.0, (1.0, 8.0));
        assert_eq!(c.lights, 0b1);
        assert_eq!(
            c.diffuse[0],
            pack(Vec3::new(1.0, 0.5, 0.0).map(encode)),
            "alone, a light keeps its colour"
        );
        let green = |c: u32| ((c >> 8) & 0xff) as f32 / 255.0;
        let highlight = green(c.specular[0]);
        assert!(
            (highlight - (encode(0.54) - encode(0.5))).abs() < 0.005,
            "the highlight adds to the lit green what it adds on the desktop: {highlight}"
        );
        assert_eq!(c.specular[0] & 0xff, 0, "nothing to add to a full red");
        assert!(!c.powered, "a highlight that shows keeps the specular");
        let rough = colors(
            &Surface {
                roughness: 0.9,
                ..surface
            },
            &[sun],
            Vec3::ZERO,
            1.0,
            (0.1, 0.0),
        );
        assert_eq!(
            (rough.powered, rough.shininess, rough.specular[0]),
            (true, DIFFUSE_POWER, 0),
            "a faint one gives way to the powered diffuse"
        );
        let lamp = SlotColor {
            color: Vec3::ONE,
            specular: false,
            everywhere: false,
        };
        let hemisphere = SlotColor {
            color: Vec3::splat(0.5),
            specular: false,
            everywhere: true,
        };
        let c = colors(
            &surface,
            &[sun, hemisphere, lamp],
            Vec3::splat(0.2),
            1.0,
            (1.0, 8.0),
        );
        assert_eq!(
            (c.lights, c.specular[1], c.shininess, c.powered),
            (0b111, 0, 8.0, false),
            "the hemisphere's light has no highlight"
        );
        assert_eq!(c.ambient >> 24, 128, "the draw's alpha");
        let terms = [green(c.ambient), green(c.diffuse[0]), green(c.diffuse[1])];
        let desktop = encode(
            srgb_to_linear(0.2 * encode(0.5))
                + srgb_to_linear(encode(0.5))
                + srgb_to_linear(0.5 * encode(0.5)),
        );
        assert!(
            (terms.iter().sum::<f32>() - desktop).abs() < 0.01,
            "the sun, the hemisphere and the ambient add up to the desktop's encoded sum: {terms:?}"
        );
        assert!(
            green(c.diffuse[2]) < 1.0 - desktop + 0.01,
            "the lamp adds what is left: {}",
            green(c.diffuse[2])
        );
        let unlit = Surface {
            lit: false,
            ..surface
        };
        let c = colors(&unlit, &[sun], Vec3::splat(0.2), 1.0, (1.0, 8.0));
        assert_eq!(
            (c.lights, c.ambient),
            (0, pack(Vec3::new(1.0, 0.5, 0.0).map(encode)) | 128 << 24)
        );
    }
}
