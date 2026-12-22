use ember_core::camera2d::PixelGrid;
use ember_core::ember_gfx::{
    Filter, HudLayer, HudQuad, HudQuadFlags, SecondScreen, TextureData, TextureId,
};
use ember_core::{
    Color, Draw2d, Engine, LayerTilt, PitchFraction, SpriteColorAdjust, SpriteLayerDesc, TexelRect,
    Tilemap, TiltProjection, Transform, Vec2, ViewRect2d, frame_texel_rect, is_flipped_x,
    layer_centre_offset,
};

use crate::mask::Mask;
use crate::texture::{drawable, srgb_encode};

pub const FULL_UV: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
pub const WHITE: Color = Color {
    r: 1.0,
    g: 1.0,
    b: 1.0,
    a: 1.0,
};

pub type Mat4 = [[f32; 4]; 4];
pub const IDENTITY: Mat4 = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    White,
    Texture(u64),
    Glyphs(u32),
    Mask(u32),
}

impl Source {
    pub fn is_coverage(self) -> bool {
        matches!(self, Source::Glyphs(_) | Source::Mask(_))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Blend {
    #[default]
    Alpha,
    Additive,
    Opaque,
    Premultiplied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Adjust {
    pub add: u32,
    pub sub: u32,
    pub saturation: u8,
}

impl Adjust {
    pub fn of(adjust: &SpriteColorAdjust) -> Option<Adjust> {
        if adjust.is_unchanged() {
            return None;
        }
        let byte = |c: f32| (srgb_encode(c.abs().min(1.0)) * 255.0 + 0.5) as u32;
        let [mut add, mut sub] = [0, 0];
        for (shift, c) in [adjust.add_color.x, adjust.add_color.y, adjust.add_color.z]
            .into_iter()
            .enumerate()
        {
            let part = if c > 0.0 { &mut add } else { &mut sub };
            *part |= byte(c) << (shift * 8);
        }
        Some(Adjust {
            add,
            sub,
            saturation: (adjust.saturation.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    pub source: Source,
    pub center: Vec2,
    pub size: Vec2,
    pub angle: f32,
    pub uv: [f32; 4],
    pub colors: [u32; 4],
    pub blend: Blend,
    pub adjust: Option<Adjust>,
    pub scissor: Option<[u16; 4]>,
    pub view: u16,
}

impl Quad {
    pub fn new(
        source: Source,
        center: Vec2,
        size: Vec2,
        angle: f32,
        uv: [f32; 4],
        color: Color,
    ) -> Quad {
        Quad {
            source,
            center,
            size,
            angle,
            uv,
            colors: [rgba32(color); 4],
            blend: Blend::Alpha,
            adjust: None,
            scissor: None,
            view: 0,
        }
    }

    pub fn batch(&self) -> Batch {
        Batch {
            source: self.source,
            blend: self.blend,
            adjust: self.adjust,
            scissor: self.scissor,
            view: self.view,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Batch {
    pub source: Source,
    pub blend: Blend,
    pub adjust: Option<Adjust>,
    pub scissor: Option<[u16; 4]>,
    pub view: u16,
}

pub struct Frame {
    pub quads: Vec<Quad>,
    pub views: Vec<Mat4>,
    pub masks: Vec<Mask>,
    pub(crate) scratch: Scratch,
}

#[derive(Default)]
pub(crate) struct Scratch {
    pub(crate) hud_order: Vec<usize>,
    pub(crate) clips: Vec<Option<[f32; 4]>>,
    pub(crate) opacities: Vec<f32>,
    pub(crate) columns: Vec<f32>,
    pub(crate) rows: Vec<f32>,
    pub(crate) stop_colors: Vec<[f32; 4]>,
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            quads: Vec::new(),
            views: vec![IDENTITY],
            masks: Vec::new(),
            scratch: Scratch::default(),
        }
    }
}

impl Frame {
    pub fn clear(&mut self) {
        self.quads.clear();
        self.views.clear();
        self.views.push(IDENTITY);
        self.masks.clear();
    }

    pub fn batches(&self) -> impl Iterator<Item = (Batch, &[Quad])> {
        self.quads
            .chunk_by(|a, b| a.batch() == b.batch())
            .map(|run| (run[0].batch(), run))
    }

    pub fn view(&mut self, view: Mat4) -> Option<u16> {
        if self.views.last() != Some(&view) {
            if self.views.len() > usize::from(u16::MAX) {
                return None;
            }
            self.views.push(view);
        }
        u16::try_from(self.views.len() - 1).ok()
    }
}

fn tilt_matrix(target: Vec2, c: f32, k: f32, by: f32, bw: f32) -> Mat4 {
    let (w, h) = (target.x, target.y);
    [
        [1.0, -k * w / h, 0.0, (bw - 1.0 + k) * w * 0.5],
        [0.0, c - k, 0.0, (k - c + bw - by) * h * 0.5],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, -2.0 * k / h, 0.0, k + bw],
    ]
}

#[derive(Clone, Copy, Debug)]
struct View {
    camera: Vec2,
    zoom: f32,
    half: Vec2,
    snap: bool,
    tilt: Option<LayerTilt>,
    tilted: u16,
    tilted_rect: [f32; 4],
    tilted_world: Option<ViewRect2d>,
}

impl View {
    fn new(engine: &Engine, target: Vec2, frame: &mut Frame) -> Self {
        let camera = engine.camera_2d(target);
        let zoom = if camera.zoom == 0.0 || !camera.zoom.is_finite() {
            1.0
        } else {
            camera.zoom
        };
        let mut view = View {
            camera: camera.position,
            zoom,
            half: Vec2::new(target.x * 0.5, target.y * 0.5),
            snap: engine.camera_pixel_perfect,
            tilt: engine.camera_layer_tilt.filter(|t| !t.is_flat()),
            tilted: 0,
            tilted_rect: [0.0, 0.0, target.x, target.y],
            tilted_world: None,
        };
        if let Some(tilt) = view.tilt {
            let p = TiltProjection::new(tilt.pitch());
            let Some(tilted) = frame.view(tilt_matrix(target, p.cos(), p.w_per_y(), 0.0, 1.0))
            else {
                view.tilt = None;
                return view;
            };
            view.tilted = tilted;
            view.tilted_rect = [
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
                f32::INFINITY,
                f32::INFINITY,
            ];
            let tilted = engine.projection_2d(target, tilt.first_layer());
            if let Some((min, max)) = tilted.visible_world_bounds() {
                let (a, b) = (
                    view.to_screen(Vec2::new(min.x, max.y)),
                    view.to_screen(Vec2::new(max.x, min.y)),
                );
                view.tilted_rect = [a.x, a.y, b.x, b.y];
                view.tilted_world = Some(ViewRect2d { min, max });
            }
        }
        view
    }

    fn flat_world_rect(&self) -> ViewRect2d {
        let (hx, hy) = (
            (self.half.x / self.zoom).abs(),
            (self.half.y / self.zoom).abs(),
        );
        ViewRect2d {
            min: Vec2::new(self.camera.x - hx, self.camera.y - hy),
            max: Vec2::new(self.camera.x + hx, self.camera.y + hy),
        }
    }

    fn world_rect(&self) -> Option<ViewRect2d> {
        let flat = self.flat_world_rect();
        match (self.tilt, self.tilted_world) {
            (None, _) => Some(flat),
            (Some(_), None) => None,
            (Some(_), Some(t)) => Some(ViewRect2d {
                min: Vec2::new(flat.min.x.min(t.min.x), flat.min.y.min(t.min.y)),
                max: Vec2::new(flat.max.x.max(t.max.x), flat.max.y.max(t.max.y)),
            }),
        }
    }

    fn is_tilted(&self, layer: i32) -> bool {
        self.tilt.is_some_and(|t| t.contains_layer(layer))
    }

    fn layer_view(&self, layer: i32) -> u16 {
        if self.is_tilted(layer) {
            self.tilted
        } else {
            0
        }
    }

    fn layer_world_rect(&self, layer: i32) -> Option<ViewRect2d> {
        if self.is_tilted(layer) {
            self.tilted_world
        } else {
            Some(self.flat_world_rect())
        }
    }

    fn to_screen(self, p: Vec2) -> Vec2 {
        Vec2::new(
            self.half.x + self.zoom * (p.x - self.camera.x),
            self.half.y - self.zoom * (p.y - self.camera.y),
        )
    }

    fn upright(
        &self,
        target: Vec2,
        layer: i32,
        fraction: PitchFraction,
        anchor: Vec2,
    ) -> Option<Mat4> {
        let tilt = self.tilt.filter(|t| t.contains_layer(layer))?;
        let rise = LayerTilt::offset_projection_for_layer(Some(&tilt), layer, fraction)?;
        let full = TiltProjection::new(tilt.pitch());
        let anchor_ndc = self.zoom * (anchor.y - self.camera.y) / self.half.y;
        Some(tilt_matrix(
            target,
            rise.cos(),
            rise.w_per_y(),
            anchor_ndc * (full.cos() - rise.cos()),
            1.0 + anchor_ndc * (full.w_per_y() - rise.w_per_y()),
        ))
    }

    fn snapped(&self, center: Vec2, size: Vec2) -> (Vec2, Vec2) {
        if !self.snap {
            return (center, size);
        }
        let grid = PixelGrid::for_zoom(self.zoom);
        let axis = |c: f32, s: f32| {
            if grid.is_downscaled() {
                let covered = if s == 0.0 {
                    0.0
                } else {
                    (s.abs() / grid.world_per_pixel + 0.5).floor().max(1.0)
                };
                let first = (grid.to_pixels(c) - covered * 0.5 + 0.5).floor();
                let size = covered * grid.world_per_pixel;
                (grid.to_world(first) + size * 0.5, size.copysign(s))
            } else {
                let half = s.abs() * 0.5;
                (self.snap_to_zoom(c - half) + half, s)
            }
        };
        let ((cx, sx), (cy, sy)) = (axis(center.x, size.x), axis(center.y, size.y));
        (Vec2::new(cx, cy), Vec2::new(sx, sy))
    }

    fn snap_anchor(&self, p: Vec2) -> Vec2 {
        let grid = PixelGrid::for_zoom(self.zoom);
        if self.snap && grid.is_downscaled() {
            Vec2::new(grid.snap(p.x), grid.snap(p.y))
        } else {
            self.snap_point(p)
        }
    }

    fn snap_point(&self, p: Vec2) -> Vec2 {
        if !self.snap {
            return p;
        }
        Vec2::new(self.snap_to_zoom(p.x), self.snap_to_zoom(p.y))
    }

    fn snap_to_zoom(&self, v: f32) -> f32 {
        (v * self.zoom + 0.5).floor() / self.zoom
    }

    fn world_quad(
        &self,
        source: Source,
        (center, size): (Vec2, Vec2),
        rotation: f32,
        uv: [f32; 4],
        color: Color,
    ) -> Quad {
        Quad::new(
            source,
            self.to_screen(center),
            Vec2::new(size.x * self.zoom, size.y * self.zoom),
            -rotation,
            uv,
            color,
        )
    }
}

pub fn rgba32(color: Color) -> u32 {
    let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    byte(srgb_encode(color.r))
        | byte(srgb_encode(color.g)) << 8
        | byte(srgb_encode(color.b)) << 16
        | byte(color.a) << 24
}

fn visible(center: Vec2, size: Vec2, [x0, y0, x1, y1]: [f32; 4]) -> bool {
    let reach = (size.x.abs() + size.y.abs()) * 0.5;
    center.x + reach >= x0
        && center.x - reach <= x1
        && center.y + reach >= y0
        && center.y - reach <= y1
}

fn texture(engine: &Engine, id: u64) -> Option<&TextureData> {
    engine
        .assets
        .textures
        .get(TextureId(id))
        .filter(|data| drawable(data))
}

fn source(id: u64) -> Source {
    if id == 0 {
        Source::White
    } else {
        Source::Texture(id)
    }
}

fn texel_uv(rect: TexelRect, inset: f32, (width, height): (u32, u32)) -> Option<[f32; 4]> {
    if rect.width == 0 || rect.height == 0 || width == 0 || height == 0 {
        return None;
    }
    let (w, h) = (width as f32, height as f32);
    let (x0, y0) = (rect.x as f32, rect.y as f32);
    let (x1, y1) = (x0 + rect.width as f32, y0 + rect.height as f32);
    Some([
        (x0 + inset) / w,
        (y0 + inset) / h,
        (x1 - inset) / w,
        (y1 - inset) / h,
    ])
}

fn layer_uv(layer: &SpriteLayerDesc, size: (u32, u32)) -> [f32; 4] {
    let [u0, v0, u1, v1] = texel_uv(frame_texel_rect(layer), 0.0, size).unwrap_or(FULL_UV);
    if is_flipped_x(layer) {
        [u1, v0, u0, v1]
    } else {
        [u0, v0, u1, v1]
    }
}

fn layers(
    view: &View,
    engine: &Engine,
    target: Vec2,
    (transform, sprite, adjust): (&Transform, &ember_core::SpriteLayers, &SpriteColorAdjust),
    frame: &mut Frame,
) {
    let layer = sprite.sort_layer();
    let anchor = view.snap_anchor(transform.position);
    let upright = view
        .upright(target, layer, sprite.pitch_fraction(), anchor)
        .and_then(|m| frame.view(m));
    let (origin, quad_view) = match upright {
        Some(index) => (anchor, index),
        None => (transform.position, view.layer_view(layer)),
    };
    let adjust = Adjust::of(adjust);
    for desc in sprite.layers() {
        let size = if desc.texture.0 == 0 {
            (0, 0)
        } else {
            let Some(data) = texture(engine, desc.texture.0) else {
                continue;
            };
            (data.width, data.height)
        };
        let offset = layer_centre_offset(transform, desc);
        let center = Vec2::new(origin.x + offset.x, origin.y + offset.y);
        let scaled = Vec2::new(
            desc.size.x * transform.scale.x,
            desc.size.y * transform.scale.y,
        );
        let placed = if upright.is_some() {
            (center, scaled)
        } else {
            view.snapped(center, scaled)
        };
        let mut quad = view.world_quad(
            source(desc.texture.0),
            placed,
            transform.rotation,
            layer_uv(desc, size),
            desc.tint,
        );
        quad.adjust = adjust;
        quad.view = quad_view;
        frame.quads.push(quad);
    }
}

fn tilemap(view: &View, engine: &Engine, map: &Tilemap, frame: &mut Frame) {
    let desc = map.desc();
    let Some(atlas) = texture(engine, desc.atlas.0) else {
        return;
    };
    let (tw, th) = (desc.tile_size.x, desc.tile_size.y);
    if !(tw > 0.0 && th > 0.0 && tw.is_finite() && th.is_finite()) {
        return;
    }
    let origin = view.snap_point(desc.position);
    let cells = |from: f32, to: f32, count: u32| {
        (
            from.floor().max(0.0) as u32,
            (to.ceil().max(0.0) as u32).min(count),
        )
    };
    let ((x0, x1), (y0, y1)) = match view.layer_world_rect(map.sort_layer()) {
        Some(rect) => (
            cells(
                (rect.min.x - origin.x) / tw,
                (rect.max.x - origin.x) / tw,
                desc.width,
            ),
            cells(
                (origin.y - rect.max.y) / th,
                (origin.y - rect.min.y) / th,
                desc.height,
            ),
        ),
        None => ((0, desc.width), (0, desc.height)),
    };
    let inset = if atlas.sampler.mag == Filter::Linear {
        0.5
    } else {
        0.0
    };
    let clock = engine.world.tilemaps().clock_ms();
    let tiles = map.tiles();
    let quad_view = view.layer_view(map.sort_layer());
    for y in y0..y1 {
        for x in x0..x1 {
            let Some(&id) = tiles.get(y as usize * desc.width as usize + x as usize) else {
                continue;
            };
            let Some(r) = (id != 0)
                .then(|| map.atlas_texel_rect(map.displayed_tile(id, clock)))
                .flatten()
            else {
                continue;
            };
            let Some(uv) = texel_uv(r, inset, (atlas.width, atlas.height)) else {
                continue;
            };
            let center = Vec2::new(
                origin.x + (x as f32 + 0.5) * tw,
                origin.y - (y as f32 + 0.5) * th,
            );
            let mut quad = Quad::new(
                Source::Texture(desc.atlas.0),
                view.to_screen(center),
                Vec2::new(tw * view.zoom, th * view.zoom),
                0.0,
                uv,
                WHITE,
            );
            quad.view = quad_view;
            frame.quads.push(quad);
        }
    }
}

pub(crate) fn scissor([x0, y0, x1, y1]: [f32; 4], target: Vec2) -> [u16; 4] {
    let px = |v: f32, max: f32| (v - 0.5).ceil().clamp(0.0, max.max(0.0)) as u16;
    [
        px(x0, target.x),
        px(y0, target.y),
        px(x1, target.x),
        px(y1, target.y),
    ]
}

fn hud(engine: &Engine, quads: &[HudQuad], target: Vec2, frame: &mut Frame) {
    let mut order = std::mem::take(&mut frame.scratch.hud_order);
    order.clear();
    order.extend(0..quads.len());
    order.sort_unstable_by_key(|&i| (quads[i].layer, i));
    let mut last = (WHITE, rgba32(WHITE));
    for q in order.iter().map(|&i| &quads[i]) {
        let opaque = q.flags.contains(HudQuadFlags::OPAQUE);
        let finite = q.rect.is_finite()
            && q.uv_rect.is_finite()
            && q.color.is_finite()
            && q.rotation.is_finite();
        if !finite || q.rect.z <= 0.0 || q.rect.w <= 0.0 || (!opaque && q.color.w <= 0.0) {
            continue;
        }
        if q.texture != TextureId::NULL && texture(engine, q.texture.0).is_none() {
            continue;
        }
        let mut rect = [q.rect.x, q.rect.y, q.rect.x + q.rect.z, q.rect.y + q.rect.w];
        let mut uv = q.uv_rect.to_array();
        let mut cut = None;
        if let Some(c) = q.clip {
            let clip = [c.x, c.y, c.x + c.z.max(0.0), c.y + c.w.max(0.0)];
            if !c.is_finite() || clip[0] >= clip[2] || clip[1] >= clip[3] {
                continue;
            }
            if q.rotation == 0.0 {
                let Some(clipped) = clipped(rect, uv, clip) else {
                    continue;
                };
                (rect, uv) = clipped;
            } else {
                let px = scissor(clip, target);
                if px[0] >= px[2] || px[1] >= px[3] {
                    continue;
                }
                cut = Some(px);
            }
        }
        let center = Vec2::new((rect[0] + rect[2]) * 0.5, (rect[1] + rect[3]) * 0.5);
        let size = Vec2::new(rect[2] - rect[0], rect[3] - rect[1]);
        if !visible(center, size, [0.0, 0.0, target.x, target.y]) {
            continue;
        }
        let color = Color {
            r: q.color.x,
            g: q.color.y,
            b: q.color.z,
            a: if opaque { 1.0 } else { q.color.w },
        };
        if last.0 != color {
            last = (color, rgba32(color));
        }
        let blend = if opaque {
            Blend::Opaque
        } else if q.flags.contains(HudQuadFlags::ADDITIVE) {
            Blend::Additive
        } else {
            Blend::Alpha
        };
        frame.quads.push(Quad {
            source: source(q.texture.0),
            center,
            size,
            angle: q.rotation,
            uv,
            colors: [last.1; 4],
            blend,
            adjust: None,
            scissor: cut,
            view: 0,
        });
    }
    frame.scratch.hud_order = order;
}

fn clipped(
    rect: [f32; 4],
    [u0, v0, u1, v1]: [f32; 4],
    clip: [f32; 4],
) -> Option<([f32; 4], [f32; 4])> {
    if !(rect[0] < rect[2] && rect[1] < rect[3]) {
        return None;
    }
    let cut = [
        rect[0].max(clip[0]),
        rect[1].max(clip[1]),
        rect[2].min(clip[2]),
        rect[3].min(clip[3]),
    ];
    if cut[0] >= cut[2] || cut[1] >= cut[3] {
        return None;
    }
    let u = |x: f32| u0 + (u1 - u0) * (x - rect[0]) / (rect[2] - rect[0]);
    let v = |y: f32| v0 + (v1 - v0) * (y - rect[1]) / (rect[3] - rect[1]);
    Some((cut, [u(cut[0]), v(cut[1]), u(cut[2]), v(cut[3])]))
}

fn drawable_target(target: Vec2) -> bool {
    target.x > 0.0 && target.y > 0.0 && target.x.is_finite() && target.y.is_finite()
}

pub fn collect(engine: &Engine, target: Vec2, frame: &mut Frame) {
    frame.clear();
    if !drawable_target(target) {
        return;
    }
    let view = View::new(engine, target, frame);
    let flat_rect = [0.0, 0.0, target.x, target.y];
    engine
        .world
        .for_each_draw_2d_in_view(view.world_rect(), |draw| {
            let from = frame.quads.len();
            let layer = draw.sort_layer();
            match draw {
                Draw2d::Sprite {
                    transform,
                    sprite,
                    color_adjust,
                    ..
                } => {
                    let size = Vec2::new(
                        sprite.size.x * transform.scale.x,
                        sprite.size.y * transform.scale.y,
                    );
                    let mut quad = view.world_quad(
                        Source::White,
                        view.snapped(transform.position, size),
                        transform.rotation,
                        FULL_UV,
                        sprite.color,
                    );
                    quad.adjust = Adjust::of(color_adjust);
                    quad.view = view.layer_view(layer);
                    frame.quads.push(quad);
                }
                Draw2d::Layers {
                    transform,
                    sprite,
                    color_adjust,
                    ..
                } => layers(
                    &view,
                    engine,
                    target,
                    (transform, sprite, color_adjust),
                    frame,
                ),
                Draw2d::Tilemap { map, .. } => tilemap(&view, engine, map, frame),
            }
            let rect = if view.is_tilted(layer) {
                view.tilted_rect
            } else {
                flat_rect
            };
            let mut at = from;
            for i in from..frame.quads.len() {
                let quad = frame.quads[i];
                if (quad.view != 0 && quad.view != view.tilted)
                    || visible(quad.center, quad.size, rect)
                {
                    frame.quads[at] = quad;
                    at += 1;
                }
            }
            frame.quads.truncate(at);
        });
    if let Some(layer) = engine.services.get::<HudLayer>() {
        hud(engine, &layer.quads, target, frame);
    }
}

pub fn collect_second(engine: &Engine, frame: &mut Frame) {
    frame.clear();
    let Some(screen) = engine.services.get::<SecondScreen>() else {
        return;
    };
    let target = Vec2::new(screen.size.x, screen.size.y);
    if drawable_target(target) {
        hud(engine, &screen.quads, target, frame);
    }
}

#[cfg(test)]
mod tests {
    use ember_abi::{Texture, Vec3, sprite_layer_flags};
    use ember_core::ember_gfx::{HudQuad, Vec4};
    use ember_core::{Camera, Sprite, SpriteSort, TilemapDesc};

    use super::*;

    const TOP: Vec2 = Vec2::new(400.0, 240.0);

    fn frame(engine: &Engine) -> Frame {
        let mut frame = Frame::default();
        collect(engine, TOP, &mut frame);
        frame
    }

    fn quads(engine: &Engine) -> Vec<Quad> {
        frame(engine).quads
    }

    fn texture_of(engine: &mut Engine, width: u32, height: u32, mag: Filter) -> Texture {
        let mut data = TextureData {
            width,
            height,
            pixels: vec![255; (width * height * 4) as usize],
            ..Default::default()
        };
        data.sampler.mag = mag;
        Texture(engine.assets.textures.insert(data).0)
    }

    fn red(a: f32) -> Color {
        Color {
            r: 1.0,
            g: 0.0,
            b: 0.0,
            a,
        }
    }

    fn apply(m: &Mat4, p: Vec2) -> Vec2 {
        let row = |r: [f32; 4]| r[0] * p.x + r[1] * p.y + r[3];
        let w = row(m[3]);
        Vec2::new(row(m[0]) / w, row(m[1]) / w)
    }

    fn close(a: Vec2, b: Vec2) -> bool {
        (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3
    }

    #[test]
    fn a_sprite_is_centred_on_its_position_in_window_pixels() {
        let mut engine = Engine::new();
        let id = engine.world.spawn();
        *engine.world.transform_mut(id).unwrap() = Transform {
            position: Vec2::new(10.0, 20.0),
            rotation: 0.5,
            scale: Vec2::new(2.0, -1.0),
        };
        engine.world.set_sprite(
            id,
            Sprite {
                size: Vec2::new(8.0, 4.0),
                color: red(0.5),
                layer: 0,
            },
        );
        engine.camera = Camera {
            position: Vec2::new(10.0, 0.0),
            zoom: 2.0,
        };
        assert_eq!(
            quads(&engine),
            [Quad::new(
                Source::White,
                Vec2::new(200.0, 80.0),
                Vec2::new(32.0, -8.0),
                -0.5,
                FULL_UV,
                red(0.5)
            )]
        );
    }

    #[test]
    fn a_pixel_perfect_camera_snaps_like_ember_render() {
        let mut engine = Engine::new();
        engine.camera_pixel_perfect = true;
        let view = |engine: &Engine| View::new(engine, TOP, &mut Frame::default());
        engine.camera = Camera {
            position: Vec2::ZERO,
            zoom: 2.0,
        };
        let v = view(&engine);
        assert_eq!(
            v.snapped(Vec2::new(10.3, -4.1), Vec2::new(3.0, 2.25)),
            (Vec2::new(10.5, -3.875), Vec2::new(3.0, 2.25))
        );
        assert_eq!(v.snap_anchor(Vec2::new(10.3, -4.1)), Vec2::new(10.5, -4.0));
        assert_eq!(v.snap_point(Vec2::new(10.3, -4.1)), Vec2::new(10.5, -4.0));
        engine.camera.zoom = 0.5;
        let v = view(&engine);
        assert_eq!(
            v.snapped(Vec2::new(10.3, -4.1), Vec2::new(3.0, -1.0)),
            (Vec2::new(9.5, -3.5), Vec2::new(4.0, -2.0)),
            "two-unit pixels, offset to the edge"
        );
        assert_eq!(v.snap_anchor(Vec2::new(10.3, -4.1)), Vec2::new(9.5, -4.5));
        assert_eq!(
            v.snap_point(Vec2::new(10.3, -4.1)),
            Vec2::new(10.0, -4.0),
            "a tilemap origin has no edge offset"
        );
        engine.camera_pixel_perfect = false;
        let v = view(&engine);
        assert_eq!(
            v.snapped(Vec2::new(10.3, -4.1), Vec2::new(3.0, -1.0)),
            (Vec2::new(10.3, -4.1), Vec2::new(3.0, -1.0))
        );
        assert_eq!(
            (
                v.snap_anchor(Vec2::new(10.3, -4.1)),
                v.snap_point(Vec2::new(10.3, -4.1))
            ),
            (Vec2::new(10.3, -4.1), Vec2::new(10.3, -4.1))
        );
    }

    #[test]
    fn colours_are_srgb_encoded_with_red_in_the_low_byte() {
        assert_eq!(
            rgba32(Color {
                r: 1.0,
                g: 0.0,
                b: 0.0,
                a: 1.0
            }),
            0xff00_00ff
        );
        assert_eq!(
            rgba32(Color {
                r: 0.0,
                g: 0.214,
                b: 2.0,
                a: 0.5
            }),
            0x80ff_7f00
        );
    }

    #[test]
    fn hud_quads_keep_their_own_colours_through_runs_of_one_colour() {
        let mut engine = Engine::new();
        let half = Vec4::new(0.214, 0.0, 1.0, 0.5);
        let quad = |color, flags| HudQuad {
            rect: Vec4::new(10.0, 10.0, 20.0, 4.0),
            color,
            flags,
            ..Default::default()
        };
        engine.services.insert(HudLayer {
            quads: vec![
                quad(half, HudQuadFlags::default()),
                quad(half, HudQuadFlags::default()),
                quad(half, HudQuadFlags::OPAQUE),
                quad(Vec4::ONE, HudQuadFlags::default()),
            ],
        });
        let colors: Vec<_> = quads(&engine).iter().map(|q| q.colors).collect();
        assert_eq!(
            colors,
            [
                [0x80ff_007f; 4],
                [0x80ff_007f; 4],
                [0xffff_007f; 4],
                [u32::MAX; 4]
            ]
        );
    }

    #[test]
    fn sprites_outside_the_view_are_dropped() {
        let mut engine = Engine::new();
        let id = engine.world.spawn();
        *engine.world.transform_mut(id).unwrap() = Transform {
            position: Vec2::new(230.0, 0.0),
            rotation: 0.0,
            scale: Vec2::ONE,
        };
        engine.world.set_sprite(
            id,
            Sprite {
                size: Vec2::new(8.0, 8.0),
                color: WHITE,
                layer: 0,
            },
        );
        assert!(quads(&engine).is_empty());
        *engine.world.transform_mut(id).unwrap() = Transform {
            position: Vec2::new(200.0, 0.0),
            rotation: 0.0,
            scale: Vec2::ONE,
        };
        assert_eq!(quads(&engine).len(), 1);
    }

    #[test]
    fn layers_take_their_frame_from_the_texture_and_mirror_on_flip() {
        let mut engine = Engine::new();
        let sheet = texture_of(&mut engine, 64, 32, Filter::Nearest);
        let layer = SpriteLayerDesc {
            texture: sheet,
            size: Vec2::new(16.0, 16.0),
            offset: Vec2::new(4.0, 0.0),
            tint: WHITE,
            frame_width: 16,
            frame_height: 16,
            columns: 4,
            frame: 5,
            flags: sprite_layer_flags::FLIP_X,
            ..Default::default()
        };
        let id = engine.world.spawn();
        engine.world.set_sprite_layers(
            id,
            0,
            SpriteSort::Layer,
            &[
                layer,
                SpriteLayerDesc {
                    texture: Texture(0),
                    size: Vec2::new(2.0, 2.0),
                    tint: red(1.0),
                    ..Default::default()
                },
            ],
        );
        let quads = quads(&engine);
        assert_eq!(quads[0].center, Vec2::new(204.0, 120.0));
        assert_eq!(quads[0].uv, [0.5, 0.5, 0.25, 1.0]);
        assert_eq!(
            quads[1],
            Quad::new(
                Source::White,
                Vec2::new(200.0, 120.0),
                Vec2::new(2.0, 2.0),
                0.0,
                FULL_UV,
                red(1.0)
            )
        );
    }

    #[test]
    fn a_tilemap_draws_its_visible_cells_down_from_its_top_left() {
        let mut engine = Engine::new();
        let atlas = texture_of(&mut engine, 32, 16, Filter::Linear);
        let desc = TilemapDesc {
            atlas,
            tile_width: 16,
            tile_height: 16,
            atlas_columns: 2,
            width: 100,
            height: 2,
            tile_size: Vec2::new(16.0, 16.0),
            position: Vec2::new(-200.0, 120.0),
            ..Default::default()
        };
        let map = engine.world.tilemaps_mut().create(desc).unwrap();
        engine
            .world
            .tilemaps_mut()
            .get_mut(map)
            .unwrap()
            .set_tiles(0, 0, 2, 2, &[1, 0, 0, 2]);
        let quads = quads(&engine);
        assert_eq!(quads.len(), 2);
        assert_eq!(
            (quads[0].center, quads[0].size),
            (Vec2::new(8.0, 8.0), Vec2::new(16.0, 16.0))
        );
        assert_eq!(
            quads[0].uv,
            [0.5 / 32.0, 0.5 / 16.0, 15.5 / 32.0, 15.5 / 16.0]
        );
        assert_eq!(quads[1].center, Vec2::new(24.0, 24.0));
        assert_eq!(quads[1].uv[0], 16.5 / 32.0);
    }

    #[test]
    fn the_hud_follows_the_world_sorted_by_layer() {
        let mut engine = Engine::new();
        let quad = |layer, x| HudQuad {
            rect: Vec4::new(x, 10.0, 20.0, 4.0),
            color: Vec4::ONE,
            layer,
            ..Default::default()
        };
        engine.services.insert(HudLayer {
            quads: vec![quad(1, 0.0), quad(0, 100.0)],
        });
        assert_eq!(
            quads(&engine).iter().map(|q| q.center).collect::<Vec<_>>(),
            [Vec2::new(110.0, 12.0), Vec2::new(10.0, 12.0)]
        );
    }

    #[test]
    fn hud_quads_are_skipped_and_clipped_like_the_wgpu_renderer() {
        let mut engine = Engine::new();
        let quad = |x, color: Vec4, clip| HudQuad {
            rect: Vec4::new(x, 0.0, 20.0, 10.0),
            color,
            clip,
            ..Default::default()
        };
        let clear = Vec4::new(1.0, 1.0, 1.0, 0.0);
        engine.services.insert(HudLayer {
            quads: vec![
                quad(0.0, clear, None),
                HudQuad {
                    flags: HudQuadFlags::OPAQUE,
                    ..quad(1.0, clear, None)
                },
                HudQuad {
                    rect: Vec4::new(0.0, 0.0, 0.0, 10.0),
                    ..quad(0.0, Vec4::ONE, None)
                },
                quad(f32::NAN, Vec4::ONE, None),
                quad(0.0, Vec4::ONE, Some(Vec4::new(5.0, 0.0, 0.0, 10.0))),
                quad(0.0, Vec4::ONE, Some(Vec4::new(30.0, 0.0, 10.0, 10.0))),
                quad(0.0, Vec4::ONE, Some(Vec4::new(5.0, 5.0, 100.0, 100.0))),
                HudQuad {
                    rotation: 0.5,
                    ..quad(0.0, Vec4::ONE, Some(Vec4::new(5.2, 5.0, 4.6, 100.0)))
                },
                HudQuad {
                    rotation: 0.5,
                    ..quad(390.0, Vec4::ONE, Some(Vec4::new(400.0, 0.0, 50.0, 10.0)))
                },
                HudQuad {
                    rotation: 0.5,
                    ..quad(0.0, Vec4::ONE, Some(Vec4::new(0.0, 240.0, 10.0, 50.0)))
                },
                HudQuad {
                    flags: HudQuadFlags::ADDITIVE,
                    ..quad(0.0, Vec4::ONE, None)
                },
            ],
        });
        let quads = quads(&engine);
        assert_eq!(
            quads.len(),
            4,
            "a rotated quad whose clip is off the screen is skipped"
        );
        assert_eq!(
            (quads[0].center, quads[0].colors[0] >> 24, quads[0].blend),
            (Vec2::new(11.0, 5.0), 255, Blend::Opaque),
            "opaque keeps a transparent colour"
        );
        assert_eq!(
            (quads[1].center, quads[1].size, quads[1].uv),
            (
                Vec2::new(12.5, 7.5),
                Vec2::new(15.0, 5.0),
                [0.25, 0.5, 1.0, 1.0]
            )
        );
        assert_eq!(
            (quads[2].size, quads[2].uv),
            (Vec2::new(20.0, 10.0), FULL_UV),
            "a rotated quad is not cut"
        );
        assert_eq!(
            quads[2].scissor,
            Some([5, 5, 10, 105]),
            "but the pixels with centres in its clip are drawn"
        );
        assert_eq!((quads[3].blend, quads[3].scissor), (Blend::Additive, None));
        assert_eq!(scissor([-10.0, 0.4, 500.0, 300.0], TOP), [0, 0, 400, 240]);
    }

    #[test]
    fn hud_quads_off_the_screen_are_culled_but_edge_quads_stay() {
        let mut engine = Engine::new();
        let quad = |x, y, rotation| HudQuad {
            rect: Vec4::new(x, y, 20.0, 10.0),
            color: Vec4::ONE,
            rotation,
            ..Default::default()
        };
        engine.services.insert(HudLayer {
            quads: vec![
                quad(430.0, 0.0, 0.0),
                quad(-40.0, 0.0, 0.0),
                quad(0.0, 260.0, 0.0),
                quad(390.0, 235.0, 0.0),
                quad(-20.0, -10.0, 0.0),
                quad(-24.0, 0.0, 1.2),
            ],
        });
        let centers = quads(&engine).iter().map(|q| q.center).collect::<Vec<_>>();
        assert_eq!(
            centers,
            [
                Vec2::new(400.0, 240.0),
                Vec2::new(-10.0, -5.0),
                Vec2::new(-14.0, 5.0)
            ],
            "touching or rotating into the screen keeps a quad"
        );
    }

    #[test]
    fn a_new_frame_has_the_identity_view_and_views_stop_at_u16() {
        let mut frame = Frame::default();
        assert_eq!(frame.views, [IDENTITY]);
        let moved = |x: f32| {
            [
                [1.0, 0.0, 0.0, x],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ]
        };
        assert_eq!(frame.view(IDENTITY), Some(0));
        assert_eq!(
            (frame.view(moved(1.0)), frame.view(moved(1.0))),
            (Some(1), Some(1)),
            "a repeated view is shared"
        );
        for i in frame.views.len()..=usize::from(u16::MAX) {
            frame.views.push(moved(i as f32));
        }
        let last = *frame.views.last().unwrap();
        assert_eq!(frame.view(last), Some(u16::MAX));
        assert_eq!(
            frame.view(moved(-1.0)),
            None,
            "past u16::MAX rather than wrapping to 0"
        );
        assert_eq!(frame.views.len(), 1 << 16);
        frame.clear();
        assert_eq!(frame.views, [IDENTITY]);
    }

    #[test]
    fn degenerate_targets_rects_and_tiles_draw_nothing_and_never_panic() {
        let mut engine = Engine::new();
        engine.services.insert(HudLayer {
            quads: vec![HudQuad {
                rect: Vec4::new(0.0, 0.0, 20.0, 10.0),
                color: Vec4::ONE,
                ..Default::default()
            }],
        });
        let id = engine.world.spawn();
        engine.world.set_sprite(
            id,
            Sprite {
                size: Vec2::new(8.0, 8.0),
                color: WHITE,
                layer: 0,
            },
        );
        for target in [
            Vec2::ZERO,
            Vec2::new(-4.0, 240.0),
            Vec2::new(f32::NAN, 240.0),
            Vec2::new(f32::INFINITY, 240.0),
        ] {
            let mut frame = Frame::default();
            collect(&engine, target, &mut frame);
            assert!(frame.quads.is_empty(), "{target:?}");
            assert_eq!(frame.views, [IDENTITY]);
        }
        engine.camera.zoom = f32::NAN;
        assert_eq!(quads(&engine).len(), 2, "a broken zoom draws at 1");
        assert_eq!(
            scissor([0.0, 0.0, 10.0, 10.0], Vec2::new(-1.0, f32::NAN)),
            [0; 4]
        );
        assert_eq!(
            clipped([5.0, 0.0, 5.0, 10.0], FULL_UV, [0.0, 0.0, 10.0, 10.0]),
            None,
            "an empty rect has no uv to cut"
        );
        assert_eq!(
            clipped([0.0, f32::NAN, 5.0, 10.0], FULL_UV, [0.0, 0.0, 10.0, 10.0]),
            None
        );
        let rect = |width, height| TexelRect {
            x: 2,
            y: 2,
            width,
            height,
        };
        assert_eq!(texel_uv(rect(0, 4), 0.0, (8, 8)), None);
        assert_eq!(texel_uv(rect(4, 4), 0.0, (0, 8)), None);
        assert_eq!(
            texel_uv(rect(4, 4), 0.5, (8, 8)),
            Some([2.5 / 8.0, 2.5 / 8.0, 5.5 / 8.0, 5.5 / 8.0])
        );
    }

    #[test]
    fn tiles_past_the_tile_list_or_with_broken_sizes_are_skipped() {
        let mut engine = Engine::new();
        let atlas = texture_of(&mut engine, 32, 16, Filter::Nearest);
        let desc = TilemapDesc {
            atlas,
            tile_width: 16,
            tile_height: 16,
            atlas_columns: 2,
            width: 2,
            height: 2,
            tile_size: Vec2::new(f32::INFINITY, 16.0),
            ..Default::default()
        };
        let map = engine.world.tilemaps_mut().create(desc).unwrap();
        engine
            .world
            .tilemaps_mut()
            .get_mut(map)
            .unwrap()
            .set_tiles(0, 0, 2, 2, &[1, 1, 1, 1]);
        assert!(quads(&engine).is_empty());
    }

    #[test]
    fn second_screen_quads_draw_only_on_the_second_screen() {
        let mut engine = Engine::new();
        let quad = |x| HudQuad {
            rect: Vec4::new(x, 10.0, 20.0, 4.0),
            color: Vec4::ONE,
            ..Default::default()
        };
        engine.services.insert(HudLayer {
            quads: vec![quad(2.0)],
        });
        let mut frame = Frame::default();
        collect_second(&engine, &mut frame);
        assert!(frame.quads.is_empty(), "no second screen");
        engine.services.insert(SecondScreen {
            size: ember_core::ember_gfx::Vec2::new(320.0, 240.0),
            quads: vec![quad(1.0), quad(3.0)],
        });
        collect(&engine, TOP, &mut frame);
        assert_eq!(
            frame.quads.iter().map(|q| q.center.x).collect::<Vec<_>>(),
            [12.0]
        );
        collect_second(&engine, &mut frame);
        assert_eq!(
            frame.quads.iter().map(|q| q.center.x).collect::<Vec<_>>(),
            [11.0, 13.0]
        );
    }

    #[test]
    fn the_hud_reuses_its_sort_buffer_between_frames() {
        let mut engine = Engine::new();
        let quad = |layer, x| HudQuad {
            rect: Vec4::new(x, 10.0, 20.0, 4.0),
            color: Vec4::ONE,
            layer,
            ..Default::default()
        };
        engine.services.insert(HudLayer {
            quads: (0..64).map(|i| quad(i % 3, i as f32)).collect(),
        });
        let mut frame = Frame::default();
        collect(&engine, TOP, &mut frame);
        let order = (
            frame.scratch.hud_order.as_ptr(),
            frame.scratch.hud_order.capacity(),
        );
        collect(&engine, TOP, &mut frame);
        assert_eq!(
            (
                frame.scratch.hud_order.as_ptr(),
                frame.scratch.hud_order.capacity()
            ),
            order
        );
        let layers_then_submission: Vec<_> =
            frame.quads.iter().map(|q| q.center.x - 10.0).collect();
        let expected: Vec<_> = (0..3)
            .flat_map(|layer| (0..64).filter(move |i| i % 3 == layer))
            .map(|i| i as f32)
            .collect();
        assert_eq!(layers_then_submission, expected);
    }

    #[test]
    fn batches_are_runs_of_quads_that_share_texture_and_state() {
        let quad = |source, blend| Quad {
            blend,
            ..Quad::new(source, Vec2::ZERO, Vec2::ONE, 0.0, FULL_UV, WHITE)
        };
        let quads = vec![
            quad(Source::White, Blend::Alpha),
            quad(Source::White, Blend::Alpha),
            quad(Source::Texture(1), Blend::Alpha),
            quad(Source::Texture(1), Blend::Additive),
            Quad {
                scissor: Some([0, 0, 4, 4]),
                ..quad(Source::Texture(1), Blend::Additive)
            },
            quad(Source::White, Blend::Alpha),
        ];
        let frame = Frame {
            quads,
            ..Frame::default()
        };
        let runs: Vec<_> = frame
            .batches()
            .map(|(batch, quads)| (batch.source, batch.blend, quads.len()))
            .collect();
        assert_eq!(
            runs,
            [
                (Source::White, Blend::Alpha, 2),
                (Source::Texture(1), Blend::Alpha, 1),
                (Source::Texture(1), Blend::Additive, 1),
                (Source::Texture(1), Blend::Additive, 1),
                (Source::White, Blend::Alpha, 1)
            ]
        );
        assert_eq!(
            frame.batches().nth(3).unwrap().0.scissor,
            Some([0, 0, 4, 4])
        );
    }

    #[test]
    fn colour_adjusts_are_split_into_positive_and_negative_encoded_parts() {
        assert_eq!(Adjust::of(&SpriteColorAdjust::UNCHANGED), None);
        let adjust = SpriteColorAdjust {
            add_color: Vec3::new(1.0, -0.214, 0.0),
            saturation: 2.0,
        };
        assert_eq!(
            Adjust::of(&adjust),
            Some(Adjust {
                add: 0xff,
                sub: 0x7f00,
                saturation: 255
            })
        );
        let grey = SpriteColorAdjust {
            add_color: Vec3::ZERO,
            saturation: 0.0,
        };
        assert_eq!(
            Adjust::of(&grey),
            Some(Adjust {
                add: 0,
                sub: 0,
                saturation: 0
            })
        );
        let mut engine = Engine::new();
        let id = engine.world.spawn();
        engine.world.set_sprite(
            id,
            Sprite {
                size: Vec2::new(8.0, 8.0),
                color: WHITE,
                layer: 0,
            },
        );
        engine.world.set_sprite_color_adjust(id, grey);
        assert_eq!(quads(&engine)[0].adjust, Adjust::of(&grey));
    }

    #[test]
    fn tilted_layers_draw_through_the_tilt_like_ember_core_projects_them() {
        let mut engine = Engine::new();
        engine.window_size = TOP;
        engine.camera = Camera {
            position: Vec2::new(5.0, 10.0),
            zoom: 1.5,
        };
        engine.camera_layer_tilt = Some(LayerTilt::new(1, 2, 0.4).unwrap());
        let mut f = Frame::default();
        let view = View::new(&engine, TOP, &mut f);
        let projection = engine.projection_2d(TOP, 1);
        for p in [
            Vec2::new(0.0, 0.0),
            Vec2::new(-80.0, 60.0),
            Vec2::new(100.0, -70.0),
        ] {
            assert!(
                close(
                    apply(&f.views[view.tilted as usize], view.to_screen(p)),
                    projection.world_to_screen(p).unwrap()
                ),
                "{p:?}"
            );
        }
        let flat = engine.world.spawn();
        engine.world.set_sprite(
            flat,
            Sprite {
                size: Vec2::new(8.0, 8.0),
                color: WHITE,
                layer: 0,
            },
        );
        let tilted = engine.world.spawn();
        engine.world.set_sprite(
            tilted,
            Sprite {
                size: Vec2::new(8.0, 8.0),
                color: WHITE,
                layer: 1,
            },
        );
        let drawn = frame(&engine);
        let views: Vec<_> = drawn.quads.iter().map(|q| q.view).collect();
        assert_eq!(views, [0, 1]);
        assert!(drawn.views[1] != IDENTITY);
    }

    #[test]
    fn upright_entities_rise_with_a_smaller_tilt_from_their_anchor() {
        let mut engine = Engine::new();
        engine.window_size = TOP;
        engine.camera_layer_tilt = Some(LayerTilt::new(0, 0, 0.5).unwrap());
        let anchor = Vec2::new(20.0, -30.0);
        let fraction = PitchFraction::new(0.25).unwrap();
        let mut f = Frame::default();
        let view = View::new(&engine, TOP, &mut f);
        let m = view.upright(TOP, 0, fraction, anchor).unwrap();
        let projection = engine.projection_2d(TOP, 0);
        let rise =
            LayerTilt::offset_projection_for_layer(engine.camera_layer_tilt.as_ref(), 0, fraction)
                .unwrap();
        for offset in [
            Vec2::new(0.0, 0.0),
            Vec2::new(6.0, 40.0),
            Vec2::new(-10.0, 15.0),
        ] {
            let clip = projection.anchored_world_to_clip(anchor, offset, Some(&rise));
            let ndc = Vec2::new(clip[0] / clip[3], clip[1] / clip[3]);
            let expected = projection.ndc_to_screen(ndc);
            let drawn = apply(
                &m,
                view.to_screen(Vec2::new(anchor.x + offset.x, anchor.y + offset.y)),
            );
            assert!(
                close(drawn, expected),
                "{offset:?}: {drawn:?} != {expected:?}"
            );
        }
        assert!(
            view.upright(TOP, 0, PitchFraction::FULL, anchor).is_none(),
            "a full fraction lies on the tilted layer"
        );
        assert!(
            view.upright(TOP, 1, fraction, anchor).is_none(),
            "outside the tilt's layers"
        );
    }
}
