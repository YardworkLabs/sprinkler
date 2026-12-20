use ember_core::ember_gfx::{Mat4, RenderSettings, ToneMapping, Vec3, Wrap};
use ember_mesh3d::light::{Kind, Light};
use ember_mesh3d::scene::{Blend, Cull, Scene, Surface};

pub const FAR_DEPTH: f32 = 1.0 - 1.0 / (1 << 19) as f32;

pub fn opengl_depth(projection: Mat4) -> Mat4 {
    let mut m = projection;
    for c in [&mut m.x_axis, &mut m.y_axis, &mut m.z_axis, &mut m.w_axis] {
        c.z = 2.0 * c.z - c.w;
    }
    m
}

pub fn far_layer(projection: Mat4) -> Mat4 {
    let mut m = projection;
    for c in [&mut m.x_axis, &mut m.y_axis, &mut m.z_axis, &mut m.w_axis] {
        c.z = FAR_DEPTH * c.w;
    }
    m
}

pub fn scene(scene: &Scene, settings: &RenderSettings) -> [[f32; 4]; 4] {
    let (sky, ground) = scene
        .lights
        .hemisphere
        .map_or((Vec3::ZERO, Vec3::ZERO), |h| {
            (h.sky * h.intensity, h.ground * h.intensity)
        });
    let tone = match settings.tone_mapping {
        ToneMapping::None => 0.0,
        ToneMapping::AcesFilmic => 1.0,
        ToneMapping::PbrNeutral => 2.0,
        ToneMapping::AgX => 3.0,
    };
    let exposure = if settings.exposure.is_finite() {
        settings.exposure.max(0.0)
    } else {
        1.0
    };
    let orthographic = scene.camera.projection.z_axis.w == 0.0;
    let up = scene
        .camera
        .view
        .transform_vector3(Vec3::Y)
        .normalize_or(Vec3::Y);
    [
        sky.extend(scene.lights.lights.len() as f32).to_array(),
        ground.extend(flag(orthographic)).to_array(),
        up.extend(tone).to_array(),
        [exposure, 0.0, 0.0, 0.0],
    ]
}

pub fn light(light: &Light, view: Mat4) -> [[f32; 4]; 4] {
    match light.kind {
        Kind::Directional { to_light } => [
            view.transform_vector3(to_light)
                .normalize_or(Vec3::Z)
                .extend(0.0)
                .to_array(),
            light.color.extend(0.0).to_array(),
            [0.0; 4],
            [0.0; 4],
        ],
        Kind::Local {
            position,
            range,
            decay,
            cone,
        } => {
            let axis = cone.map_or(Vec3::ZERO, |c| {
                view.transform_vector3(c.axis).normalize_or(Vec3::NEG_Z)
            });
            let [cos_outer, cos_inner, spot] =
                cone.map_or([0.0; 3], |c| [c.cos_outer, c.cos_inner, 1.0]);
            [
                view.transform_point3(position).extend(1.0).to_array(),
                light.color.extend(range).to_array(),
                axis.extend(decay).to_array(),
                [cos_outer, cos_inner, spot, 0.0],
            ]
        }
    }
}

pub fn material(s: &Surface) -> [[f32; 4]; 3] {
    [
        s.emissive.extend(s.metallic.clamp(0.0, 1.0)).to_array(),
        [
            s.roughness.clamp(0.0, 1.0),
            s.cutoff.unwrap_or(0.0),
            flag(s.lit),
            flag(s.tone_mapped),
        ],
        [0.0, flag(s.blend != Blend::Opaque), 0.0, 0.0],
    ]
}

pub fn passes(s: &Surface) -> &'static [(Cull, bool)] {
    match (s.cull, s.double_sided && s.lit) {
        (Cull::None, true) => &[(Cull::Front, true), (Cull::Back, false)],
        (Cull::Front, true) => &[(Cull::Front, true)],
        (Cull::Front, false) => &[(Cull::Front, false)],
        (Cull::None, false) => &[(Cull::None, false)],
        (Cull::Back, _) => &[(Cull::Back, false)],
    }
}

pub fn wrap(wrap: Wrap, image: u32, side: u32) -> Wrap {
    if image == side {
        wrap
    } else {
        Wrap::ClampToEdge
    }
}

pub fn flag(on: bool) -> f32 {
    if on { 1.0 } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use ember_core::ember_gfx::{
        AlphaMode, CullMode, Draw, HemisphereLight, LocalLight, MaterialData, MaterialId, MeshId,
        Projection, Quat, SpotCone, Vec4,
    };
    use ember_mesh3d::light;
    use ember_mesh3d::scene::Camera;

    use super::*;

    fn clip(m: Mat4, view_z: f32) -> f32 {
        let c = m * Vec4::new(0.0, 0.0, view_z, 1.0);
        c.z / c.w
    }

    #[test]
    fn depth_runs_from_minus_one_at_near_to_one_at_far() {
        let perspective = Projection::Perspective {
            fov_y: 1.0,
            near: 0.5,
            far: 50.0,
        }
        .matrix(16.0 / 9.0);
        let gl = opengl_depth(perspective);
        assert!((clip(gl, -0.5) + 1.0).abs() < 1e-5 && (clip(gl, -50.0) - 1.0).abs() < 1e-4);
        assert_eq!(gl.x_axis, perspective.x_axis, "x and y stay");
        let ortho = Projection::Orthographic {
            height: 4.0,
            near: 0.0,
            far: 10.0,
        }
        .matrix(1.0);
        assert!(
            (clip(opengl_depth(ortho), 0.0) + 1.0).abs() < 1e-6
                && (clip(opengl_depth(ortho), -10.0) - 1.0).abs() < 1e-6
        );
    }

    #[test]
    fn the_far_layer_sits_in_front_of_the_cleared_depth_at_any_distance() {
        let perspective = Projection::Perspective {
            fov_y: 1.0,
            near: 0.5,
            far: 50.0,
        }
        .matrix(1.0);
        for z in [-0.6, -10.0, -5000.0] {
            let depth = (clip(far_layer(perspective), z) + 1.0) / 2.0;
            assert!(depth < 1.0 && depth > 1.0 - 1e-5, "{depth} at {z}");
        }
        assert!(
            clip(
                far_layer(
                    Projection::Orthographic {
                        height: 4.0,
                        near: 0.0,
                        far: 10.0
                    }
                    .matrix(1.0)
                ),
                -500.0
            ) < 1.0
        );
    }

    #[test]
    fn lights_go_to_view_space_with_their_shapes() {
        let view = Mat4::from_rotation_translation(
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            Vec3::new(0.0, 0.0, -2.0),
        );
        let sun = light::directional(&ember_core::ember_gfx::DirectionalLight {
            direction: Vec3::NEG_X,
            color: Vec3::ONE,
            intensity: 2.0,
            shadow: None,
        });
        let [to_light, color, ..] = super::light(&sun, view);
        assert!(
            Vec3::from_slice(&to_light).abs_diff_eq(view.transform_vector3(Vec3::X), 1e-6)
                && to_light[3] == 0.0
        );
        assert_eq!(color, [2.0, 2.0, 2.0, 0.0]);
        let cone = SpotCone {
            direction: Vec3::NEG_Z,
            angle: 0.5,
            penumbra: 0.5,
        };
        let spot = light::local(&LocalLight {
            position: Vec3::new(1.0, 2.0, 3.0),
            range: 6.0,
            decay: 1.5,
            cone: Some(cone),
            ..Default::default()
        });
        let [position, color, axis, shape] = super::light(&spot, view);
        assert!(
            Vec3::from_slice(&position)
                .abs_diff_eq(view.transform_point3(Vec3::new(1.0, 2.0, 3.0)), 1e-6)
                && position[3] == 1.0
        );
        assert_eq!((color[3], axis[3]), (6.0, 1.5), "range and decay");
        assert!(
            Vec3::from_slice(&axis).abs_diff_eq(view.transform_vector3(Vec3::NEG_Z), 1e-6)
                && axis[0].abs() > 0.9
        );
        assert_eq!(shape, [0.5f32.cos(), 0.25f32.cos(), 1.0, 0.0]);
        let point = light::local(&LocalLight::default());
        assert_eq!(super::light(&point, view)[3], [0.0; 4], "no cone");
    }

    #[test]
    fn the_scene_carries_the_hemisphere_tone_mapping_and_view() {
        let mut scene = Scene {
            camera: Camera {
                view: Mat4::from_rotation_x(0.5),
                projection: Projection::Orthographic {
                    height: 2.0,
                    near: 0.0,
                    far: 1.0,
                }
                .matrix(1.0),
            },
            ..Default::default()
        };
        scene.lights.hemisphere = Some(HemisphereLight {
            sky: Vec3::new(0.5, 0.5, 1.0),
            ground: Vec3::new(0.25, 0.0, 0.0),
            intensity: 2.0,
        });
        scene
            .lights
            .lights
            .push(light::local(&LocalLight::default()));
        let mut settings = RenderSettings {
            tone_mapping: ToneMapping::AgX,
            exposure: f32::NAN,
            ..Default::default()
        };
        let u = super::scene(&scene, &settings);
        assert_eq!(
            (u[0], u[1]),
            ([1.0, 1.0, 2.0, 1.0], [0.5, 0.0, 0.0, 1.0]),
            "times intensity; one light; orthographic"
        );
        assert!(
            Vec3::from_slice(&u[2])
                .abs_diff_eq(Mat4::from_rotation_x(0.5).transform_vector3(Vec3::Y), 1e-6)
        );
        assert_eq!(
            (u[2][3], u[3][0]),
            (3.0, 1.0),
            "AgX; a broken exposure is 1"
        );
        settings.tone_mapping = ToneMapping::None;
        settings.exposure = 2.0;
        scene.camera.projection = Projection::Perspective {
            fov_y: 1.0,
            near: 0.1,
            far: 10.0,
        }
        .matrix(1.0);
        scene.lights.hemisphere = None;
        let u = super::scene(&scene, &settings);
        assert_eq!(
            (u[0], u[1][3], u[2][3], u[3][0]),
            ([0.0, 0.0, 0.0, 1.0], 0.0, 0.0, 2.0)
        );
    }

    #[test]
    fn materials_tell_the_shader_how_to_light_and_blend() {
        let draw = Draw::new(MeshId::NULL, MaterialId::NULL, Mat4::IDENTITY);
        let m = MaterialData {
            metallic: 2.0,
            roughness: 0.25,
            emissive: Vec3::ONE,
            emissive_strength: 3.0,
            alpha_mode: AlphaMode::Mask(0.4),
            ..Default::default()
        };
        assert_eq!(
            material(&Surface::new(&m, &draw)),
            [
                [3.0, 3.0, 3.0, 1.0],
                [0.25, 0.4, 1.0, 1.0],
                [0.0, 0.0, 0.0, 0.0]
            ]
        );
        let glass = MaterialData {
            unlit: true,
            tone_mapped: false,
            alpha_mode: AlphaMode::Blend,
            ..Default::default()
        };
        assert_eq!(
            material(&Surface::new(&glass, &draw))[1..],
            [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]]
        );
    }

    #[test]
    fn double_sided_lit_surfaces_draw_their_back_faces_with_turned_normals() {
        let draw = Draw::new(MeshId::NULL, MaterialId::NULL, Mat4::IDENTITY);
        let surface = |edit: fn(&mut MaterialData)| {
            let mut m = MaterialData::default();
            edit(&mut m);
            Surface::new(&m, &draw)
        };
        assert_eq!(
            passes(&surface(|m| m.double_sided = true)),
            [(Cull::Front, true), (Cull::Back, false)]
        );
        assert_eq!(
            passes(&surface(|m| {
                m.double_sided = true;
                m.state.cull = CullMode::Front;
            })),
            [(Cull::Front, true)]
        );
        assert_eq!(
            passes(&surface(|m| {
                m.double_sided = true;
                m.unlit = true;
            })),
            [(Cull::None, false)],
            "unlit needs no normals"
        );
        assert_eq!(
            passes(&surface(|m| m.state.cull = CullMode::None)),
            [(Cull::None, false)],
            "lit from the front only"
        );
        assert_eq!(passes(&surface(|_| {})), [(Cull::Back, false)]);
    }

    #[test]
    fn only_a_texture_its_image_fills_repeats() {
        assert_eq!(wrap(Wrap::Repeat, 64, 64), Wrap::Repeat);
        assert_eq!(wrap(Wrap::MirrorRepeat, 64, 64), Wrap::MirrorRepeat);
        assert_eq!(wrap(Wrap::Repeat, 48, 64), Wrap::ClampToEdge);
    }
}
