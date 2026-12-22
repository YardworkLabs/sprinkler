use std::cmp::Ordering;
use std::sync::LazyLock;

use ember_gfx::{
    Aabb, AlphaMode, AssetStore, BlendMode, CullMode, Draw, DrawFlags, Mat4, MaterialData,
    MaterialId, MeshId, Range, RenderList, TextureId, Topology, Vec3, Vec4,
};

use crate::light::{self, Lights};

static DEFAULT_MATERIAL: LazyLock<MaterialData> = LazyLock::new(MaterialData::default);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub view: Mat4,
    pub projection: Mat4,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            view: Mat4::IDENTITY,
            projection: Mat4::IDENTITY,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Blend {
    Opaque,
    Alpha,
    Premultiplied,
    Additive,
    Multiply,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cull {
    Back,
    Front,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surface {
    pub color: Vec4,
    pub texture: Option<TextureId>,
    pub emissive: Vec3,
    pub blend: Blend,
    pub cutoff: Option<f32>,
    pub cull: Cull,
    pub double_sided: bool,
    pub depth_test: bool,
    pub depth_write: bool,
    pub lit: bool,
    pub tone_mapped: bool,
    pub vertex_colors: bool,
    pub metallic: f32,
    pub roughness: f32,
    pub far: bool,
}

impl Surface {
    pub fn new(m: &MaterialData, d: &Draw) -> Self {
        let opacity = d.overrides.opacity;
        let blend = match m.state.blend {
            BlendMode::Auto if m.alpha_mode == AlphaMode::Blend => Blend::Alpha,
            BlendMode::Auto | BlendMode::Opaque if opacity < 1.0 => Blend::Alpha,
            BlendMode::Auto | BlendMode::Opaque => Blend::Opaque,
            BlendMode::Alpha => Blend::Alpha,
            BlendMode::Premultiplied => Blend::Premultiplied,
            BlendMode::Additive => Blend::Additive,
            BlendMode::Multiply => Blend::Multiply,
        };
        let cull = match m.state.cull {
            CullMode::Auto if m.double_sided => Cull::None,
            CullMode::Auto | CullMode::Back => Cull::Back,
            CullMode::Front => Cull::Front,
            CullMode::None => Cull::None,
        };
        let texture = if d.overrides.base_color_texture.is_null() {
            m.base_color_texture
        } else {
            Some(d.overrides.base_color_texture)
        };
        Surface {
            color: m.base_color * d.overrides.tint * Vec4::new(1.0, 1.0, 1.0, opacity),
            texture,
            emissive: d.emission.unwrap_or(m.emissive * m.emissive_strength),
            blend,
            cutoff: if let AlphaMode::Mask(cutoff) = m.alpha_mode {
                Some(cutoff)
            } else {
                None
            },
            cull,
            double_sided: m.double_sided,
            depth_test: m.depth_test,
            depth_write: d.overrides.depth_write.unwrap_or(m.depth_write),
            lit: !m.unlit,
            tone_mapped: m.tone_mapped,
            vertex_colors: m.vertex_colors,
            metallic: m.metallic,
            roughness: m.roughness,
            far: m.far_layer,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Item {
    pub mesh: MeshId,
    pub material: MaterialId,
    pub world: Mat4,
    pub skin: Option<Range>,
    pub surface: Surface,
    pub in_view: bool,
    order: i32,
    depth: f32,
    sequence: u32,
}

impl Item {
    pub fn palette<'a>(&self, joint_matrices: &'a [Mat4]) -> &'a [Mat4] {
        self.skin
            .and_then(|r| joint_matrices.get(palette_span(r)?))
            .unwrap_or_default()
    }
}

fn palette_span(r: Range) -> Option<std::ops::Range<usize>> {
    let start = usize::try_from(r.start).ok()?;
    Some(start..start.checked_add(usize::try_from(r.count).ok()?)?)
}

fn palette_fits(r: Range, joint_matrices: &[Mat4]) -> bool {
    palette_span(r).is_some_and(|span| span.end <= joint_matrices.len())
}

#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub camera: Camera,
    pub items: Vec<Item>,
    pub lights: Lights,
    pub culled: u32,
    pub skipped: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Frustum([Vec4; 6]);

impl Frustum {
    pub fn new(view_projection: Mat4) -> Self {
        let r = |i| view_projection.row(i);
        Self([
            r(3) + r(0),
            r(3) - r(0),
            r(3) + r(1),
            r(3) - r(1),
            r(2),
            r(3) - r(2),
        ])
    }

    pub fn sees(&self, bounds: &Aabb, far_plane: bool) -> bool {
        let planes = if far_plane { &self.0[..] } else { &self.0[..5] };
        bounds.is_empty()
            || planes.iter().all(|p| {
                let n = p.truncate();
                n.dot(Vec3::select(n.cmpge(Vec3::ZERO), bounds.max, bounds.min)) + p.w >= 0.0
            })
    }

    pub fn sees_sphere(&self, centre: Vec3, radius: f32) -> bool {
        self.0
            .iter()
            .all(|p| p.truncate().dot(centre) + p.w >= -radius * p.truncate().length())
    }
}

pub fn collect(
    list: &RenderList,
    assets: &AssetStore,
    aspect: f32,
    light_slots: usize,
    scene: &mut Scene,
) {
    let view = list.camera.view();
    let projection = list.projection_matrix(aspect);
    let frustum = Frustum::new(projection * view);
    scene.camera = Camera { view, projection };
    scene.items.clear();
    scene.culled = 0;
    scene.skipped = 0;
    for d in &list.draws {
        let Some(mesh) = assets.meshes.get(d.mesh) else {
            continue;
        };
        if mesh.topology != Topology::TriangleList
            || d.skin
                .is_some_and(|r| !palette_fits(r, &list.joint_matrices))
        {
            scene.skipped += 1;
            continue;
        }
        let surface = Surface::new(
            assets
                .materials
                .get(d.material)
                .unwrap_or(&DEFAULT_MATERIAL),
            d,
        );
        let skin = d.skin.filter(|_| mesh.is_skinned());
        let (model, anchor) = match skin {
            Some(r) => (
                Mat4::IDENTITY,
                list.joint_matrices
                    .get(r.start as usize)
                    .copied()
                    .unwrap_or(Mat4::IDENTITY),
            ),
            None => (d.world, d.world),
        };
        let culls = skin.is_none() && !d.flags.contains(DrawFlags::NO_CULL);
        let instances = match d.instances {
            Some(r) => match list.instances_in(r) {
                Some(instances) => Some(instances),
                None => {
                    scene.skipped += 1;
                    continue;
                }
            },
            None => None,
        };
        let mut push = |instance: Mat4, color: Vec4| {
            let bounds = mesh.bounds.transformed(&(instance * anchor));
            let in_view = skin.is_some() || frustum.sees(&bounds, !surface.far);
            if culls && !in_view {
                scene.culled += 1;
                return;
            }
            let centre = if bounds.is_empty() {
                (instance * anchor).w_axis.truncate()
            } else {
                bounds.center()
            };
            scene.items.push(Item {
                mesh: d.mesh,
                material: d.material,
                world: instance * model,
                skin,
                surface: Surface {
                    color: surface.color * color,
                    ..surface
                },
                in_view,
                order: d.render_order,
                depth: -view.transform_point3(centre).z,
                sequence: scene.items.len() as u32,
            });
        };
        match instances {
            Some(instances) => {
                for i in instances {
                    push(i.world, i.color);
                }
            }
            None => push(Mat4::IDENTITY, Vec4::ONE),
        }
    }
    scene.items.sort_unstable_by(drawing_order);
    light::select(
        &list.settings,
        &frustum,
        list.camera.position(),
        light_slots,
        &mut scene.lights,
    );
}

fn drawing_order(a: &Item, b: &Item) -> Ordering {
    let blended = |i: &Item| i.surface.blend != Blend::Opaque;
    let pass = |i: &Item| (!i.surface.far, blended(i));
    pass(a)
        .cmp(&pass(b))
        .then(a.order.cmp(&b.order))
        .then_with(|| {
            if blended(a) {
                b.depth.total_cmp(&a.depth)
            } else {
                (a.material, a.mesh).cmp(&(b.material, b.mesh))
            }
        })
        .then(a.sequence.cmp(&b.sequence))
}

#[cfg(test)]
mod tests {
    use ember_gfx::{Camera3d, Instance, MeshData, Projection, Quat};

    use super::*;

    fn cube(assets: &mut AssetStore) -> MeshId {
        let mut mesh = MeshData {
            positions: vec![
                Vec3::splat(-0.5),
                Vec3::splat(0.5),
                Vec3::new(0.5, -0.5, 0.5),
            ],
            ..Default::default()
        };
        mesh.recompute_bounds();
        assets.meshes.insert(mesh)
    }

    fn material(assets: &mut AssetStore, edit: impl FnOnce(&mut MaterialData)) -> MaterialId {
        let mut m = MaterialData::default();
        edit(&mut m);
        assets.materials.insert(m)
    }

    fn list() -> RenderList {
        let camera = Camera3d {
            world: Mat4::IDENTITY,
            projection: Projection::Perspective {
                fov_y: 1.0,
                near: 0.1,
                far: 100.0,
            },
        };
        RenderList {
            camera,
            ..Default::default()
        }
    }

    fn at(z: f32) -> Mat4 {
        Mat4::from_translation(Vec3::new(0.0, 0.0, z))
    }

    fn collected(list: &RenderList, assets: &AssetStore) -> Scene {
        let mut scene = Scene::default();
        collect(list, assets, 400.0 / 240.0, 8, &mut scene);
        scene
    }

    #[test]
    fn draws_out_of_view_are_culled_unless_they_ask_not_to_be() {
        let mut assets = AssetStore::new();
        let (mesh, mat) = (cube(&mut assets), material(&mut assets, |_| {}));
        let mut list = list();
        list.draws.push(Draw::new(mesh, mat, at(-5.0)));
        list.draws.push(Draw::new(mesh, mat, at(5.0)));
        list.draws.push(Draw::new(
            mesh,
            mat,
            Mat4::from_translation(Vec3::new(50.0, 0.0, -5.0)),
        ));
        let mut kept = Draw::new(mesh, mat, at(5.0));
        kept.flags = DrawFlags::NO_CULL;
        list.draws.push(kept);
        let scene = collected(&list, &assets);
        assert_eq!((scene.items.len(), scene.culled), (2, 2));
        assert_eq!(
            scene
                .items
                .iter()
                .map(|i| (i.world.w_axis.z, i.in_view))
                .collect::<Vec<_>>(),
            [(-5.0, true), (5.0, false)]
        );
        assert_eq!(scene.camera.view, Mat4::IDENTITY);
    }

    #[test]
    fn opaque_items_draw_first_and_blended_ones_back_to_front() {
        let mut assets = AssetStore::new();
        let mesh = cube(&mut assets);
        let opaque = material(&mut assets, |_| {});
        let glass = material(&mut assets, |m| m.alpha_mode = AlphaMode::Blend);
        let mut list = list();
        list.draws.push(Draw::new(mesh, glass, at(-3.0)));
        list.draws.push(Draw::new(mesh, glass, at(-9.0)));
        list.draws.push(Draw::new(mesh, opaque, at(-6.0)));
        let mut faded = Draw::new(mesh, opaque, at(-4.0));
        faded.overrides.opacity = 0.5;
        list.draws.push(faded);
        let mut late = Draw::new(mesh, glass, at(-20.0));
        late.render_order = 1;
        list.draws.push(late);
        let scene = collected(&list, &assets);
        let order: Vec<_> = scene
            .items
            .iter()
            .map(|i| (i.world.w_axis.z, i.surface.blend))
            .collect();
        assert_eq!(
            order,
            [
                (-6.0, Blend::Opaque),
                (-9.0, Blend::Alpha),
                (-4.0, Blend::Alpha),
                (-3.0, Blend::Alpha),
                (-20.0, Blend::Alpha)
            ]
        );
        assert_eq!(scene.items[2].surface.color.w, 0.5, "opacity scales alpha");
    }

    #[test]
    fn overrides_and_instances_resolve_into_items() {
        let mut assets = AssetStore::new();
        let mesh = cube(&mut assets);
        let texture = TextureId::new(7, 1);
        let mat = material(&mut assets, |m| {
            m.base_color = Vec4::new(0.5, 1.0, 1.0, 1.0);
            m.double_sided = true;
            m.emissive = Vec3::ONE;
            m.emissive_strength = 2.0;
        });
        let mut list = list();
        let mut d = Draw::new(mesh, mat, at(-2.0));
        d.overrides.tint = Vec4::new(1.0, 0.5, 1.0, 1.0);
        d.overrides.base_color_texture = texture;
        d.instances = Some(list.push_instances([
            Instance {
                world: Mat4::from_translation(Vec3::new(0.0, 0.0, -1.0)),
                color: Vec4::new(1.0, 1.0, 0.25, 1.0),
            },
            Instance {
                world: Mat4::from_translation(Vec3::new(0.0, 0.0, -3.0)),
                color: Vec4::ONE,
            },
        ]));
        list.draws.push(d);
        let scene = collected(&list, &assets);
        assert_eq!(scene.items.len(), 2);
        let s = scene.items[0].surface;
        assert_eq!(
            (s.texture, s.cull, s.emissive, s.blend),
            (Some(texture), Cull::None, Vec3::splat(2.0), Blend::Opaque)
        );
        assert_eq!(scene.items[0].surface.color, Vec4::new(0.5, 0.5, 0.25, 1.0));
        assert_eq!(
            scene.items[0].world.w_axis.z, -3.0,
            "the instance's transform comes after the draw's"
        );
        assert_eq!(scene.items[1].world.w_axis.z, -5.0);
    }

    #[test]
    fn skinned_draws_keep_world_space_vertices_and_are_never_culled() {
        let mut assets = AssetStore::new();
        let mut mesh = MeshData {
            positions: vec![Vec3::ZERO],
            joints: vec![[0; 4]],
            weights: vec![Vec4::X],
            ..Default::default()
        };
        mesh.recompute_bounds();
        let mesh = assets.meshes.insert(mesh);
        let mat = material(&mut assets, |_| {});
        let mut list = list();
        let mut d = Draw::new(
            mesh,
            mat,
            Mat4::from_rotation_translation(Quat::from_rotation_y(1.0), Vec3::new(0.0, 0.0, 30.0)),
        );
        d.skin = Some(list.push_palette([at(200.0)]));
        list.draws.push(d);
        let scene = collected(&list, &assets);
        assert_eq!(scene.items.len(), 1);
        assert_eq!(
            (scene.items[0].world, scene.items[0].skin),
            (Mat4::IDENTITY, d.skin)
        );
        assert_eq!(scene.items[0].palette(&list.joint_matrices), [at(200.0)]);
    }

    #[test]
    fn skins_past_the_palette_are_skipped_like_the_desktop_does() {
        let mut assets = AssetStore::new();
        let mut mesh = MeshData {
            positions: vec![Vec3::ZERO],
            joints: vec![[0; 4]],
            weights: vec![Vec4::X],
            ..Default::default()
        };
        mesh.recompute_bounds();
        let mesh = assets.meshes.insert(mesh);
        let mut list = list();
        let palette = list.push_palette([at(-2.0), at(-3.0)]);
        for skin in [
            Range {
                count: 3,
                ..palette
            },
            Range { start: 1, count: 2 },
            Range {
                start: u32::MAX,
                count: 2,
            },
            Range {
                start: 2,
                count: u32::MAX,
            },
        ] {
            let mut d = Draw::new(mesh, MaterialId::NULL, Mat4::IDENTITY);
            d.skin = Some(skin);
            list.draws.push(d);
        }
        let mut fits = Draw::new(mesh, MaterialId::NULL, Mat4::IDENTITY);
        fits.skin = Some(Range { start: 1, count: 1 });
        list.draws.push(fits);
        let scene = collected(&list, &assets);
        assert_eq!((scene.items.len(), scene.skipped), (1, 4));
        assert_eq!(scene.items[0].palette(&list.joint_matrices), [at(-3.0)]);
        assert_eq!(
            scene.items[0].palette(&[]),
            [],
            "a shorter palette than collected with gives no joints"
        );
    }

    #[test]
    fn instances_past_the_list_are_skipped() {
        let mut assets = AssetStore::new();
        let mesh = cube(&mut assets);
        let mut list = list();
        let mut d = Draw::new(mesh, MaterialId::NULL, at(-2.0));
        d.instances = Some(Range { start: 0, count: 4 });
        list.draws.push(d);
        let scene = collected(&list, &assets);
        assert_eq!((scene.items.len(), scene.skipped), (0, 1));
    }

    #[test]
    fn equal_items_keep_their_submission_order() {
        let mut assets = AssetStore::new();
        let mesh = cube(&mut assets);
        let mat = material(&mut assets, |_| {});
        let mut list = list();
        let tints: Vec<_> = (0..40)
            .map(|i| Vec4::new(i as f32, 1.0, 1.0, 1.0))
            .collect();
        for &tint in &tints {
            let mut d = Draw::new(mesh, mat, at(-2.0));
            d.overrides.tint = tint;
            list.draws.push(d);
        }
        let scene = collected(&list, &assets);
        assert_eq!(
            scene
                .items
                .iter()
                .map(|i| i.surface.color.x)
                .collect::<Vec<_>>(),
            tints.iter().map(|t| t.x).collect::<Vec<_>>()
        );
    }

    #[test]
    fn materials_and_draw_overrides_resolve_into_surfaces() {
        let draw = Draw::new(MeshId::NULL, MaterialId::NULL, Mat4::IDENTITY);
        let surface = |edit: fn(&mut MaterialData)| {
            let mut m = MaterialData::default();
            edit(&mut m);
            Surface::new(&m, &draw)
        };
        assert_eq!(
            surface(|m| m.state.blend = BlendMode::Premultiplied).blend,
            Blend::Premultiplied
        );
        assert_eq!(
            surface(|m| m.state.blend = BlendMode::Additive).blend,
            Blend::Additive
        );
        assert_eq!(
            surface(|m| m.state.blend = BlendMode::Multiply).blend,
            Blend::Multiply
        );
        assert_eq!(
            surface(|m| m.state.cull = CullMode::Front).cull,
            Cull::Front
        );
        let double_sided = surface(|m| m.double_sided = true);
        assert_eq!(
            (double_sided.cull, double_sided.double_sided),
            (Cull::None, true)
        );
        let culled_none = surface(|m| m.state.cull = CullMode::None);
        assert_eq!(
            (culled_none.cull, culled_none.double_sided),
            (Cull::None, false),
            "drawn from both sides, lit from one"
        );
        let masked = surface(|m| m.alpha_mode = AlphaMode::Mask(0.3));
        assert_eq!((masked.cutoff, masked.blend), (Some(0.3), Blend::Opaque));
        assert_eq!(surface(|_| {}).cutoff, None);
        let unlit = surface(|m| {
            m.unlit = true;
            m.depth_write = false;
            m.far_layer = true;
            m.tone_mapped = false;
        });
        assert_eq!(
            (unlit.lit, unlit.depth_write, unlit.far, unlit.tone_mapped),
            (false, false, true, false)
        );
        let mut writes = draw;
        writes.overrides.depth_write = Some(true);
        let m = MaterialData {
            depth_write: false,
            ..Default::default()
        };
        assert!(
            Surface::new(&m, &writes).depth_write,
            "the draw's override wins"
        );
    }

    #[test]
    fn a_missing_material_draws_with_the_default_one() {
        let mut assets = AssetStore::new();
        let mesh = cube(&mut assets);
        let mut list = list();
        list.draws.push(Draw::new(mesh, MaterialId::NULL, at(-2.0)));
        let scene = collected(&list, &assets);
        let default = Surface::new(&MaterialData::default(), &list.draws[0]);
        assert_eq!(
            scene.items.iter().map(|i| i.surface).collect::<Vec<_>>(),
            [default]
        );
    }

    #[test]
    fn the_far_layer_draws_first_and_past_the_far_plane() {
        let mut assets = AssetStore::new();
        let mesh = cube(&mut assets);
        let opaque = material(&mut assets, |_| {});
        let sky = material(&mut assets, |m| m.far_layer = true);
        let mut list = list();
        list.draws.push(Draw::new(mesh, opaque, at(-3.0)));
        list.draws.push(Draw::new(mesh, sky, at(-500.0)));
        list.draws.push(Draw::new(mesh, opaque, at(-500.0)));
        let scene = collected(&list, &assets);
        assert_eq!(
            scene
                .items
                .iter()
                .map(|i| (i.world.w_axis.z, i.surface.far))
                .collect::<Vec<_>>(),
            [(-500.0, true), (-3.0, false)]
        );
        assert_eq!(scene.culled, 1);
    }

    #[test]
    fn lines_and_points_are_skipped() {
        let mut assets = AssetStore::new();
        let lines = assets.meshes.insert(MeshData {
            positions: vec![Vec3::ZERO; 2],
            topology: Topology::LineList,
            ..Default::default()
        });
        let mut list = list();
        list.draws
            .push(Draw::new(lines, MaterialId::NULL, at(-2.0)));
        let scene = collected(&list, &assets);
        assert_eq!((scene.items.len(), scene.skipped), (0, 1));
    }
}
