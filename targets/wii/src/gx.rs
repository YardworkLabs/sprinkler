use std::collections::HashSet;
use std::ops::RangeInclusive;

use ember_core::ember_gfx::TextureData;
use ember_core::{Engine, Vec2};
use ember_quad2d::cache::{Format, Gpu, TextureCache};
use ember_quad2d::console::{self, Pass};
use ember_quad2d::draw::{self, Batch, Blend, Frame, IDENTITY, Quad, Source, rgba32};
use ember_quad2d::mask::Mask;
use ember_quad2d::texture::Layout;
use ember_text::AtlasConfig;
use ember_ui::{GlyphAtlas, Ui};

use crate::quad::{gx_color, vertices};
use crate::sys::{self, State, Texture, Vertex};
use crate::texture;

const QUADS_PER_DRAW: usize = 4096;

#[derive(Default)]
struct Gx {
    live: HashSet<*mut Texture>,
}

unsafe fn texels<'a>(tex: *mut Texture, len: usize) -> &'a mut [u8] {
    // SAFETY: as the caller promises; the slice is cut to the texture's own allocation.
    unsafe {
        std::slice::from_raw_parts_mut((*tex).data.cast::<u8>(), len.min((*tex).size as usize))
    }
}

impl Gpu for Gx {
    type Texture = *mut Texture;
    const SIDES: RangeInclusive<u32> = texture::MIN_SIZE..=texture::MAX_SIZE;

    fn create(&mut self, layout: Layout, format: Format, linear: bool) -> Option<*mut Texture> {
        let format = if format == Format::A8 {
            sys::FORMAT_I8
        } else {
            sys::FORMAT_RGBA8
        };
        let (width, height) = (
            u16::try_from(layout.width).ok()?,
            u16::try_from(layout.height).ok()?,
        );
        // SAFETY: the shim checks the sides and the format and returns null for what it does not take.
        let tex = unsafe { sys::ewii_texture_new(width, height, format, i32::from(linear)) };
        if tex.is_null() {
            return None;
        }
        self.live.insert(tex);
        Some(tex)
    }

    fn free(&mut self, tex: *mut Texture) {
        self.live.remove(&tex);
        // SAFETY: made by ewii_texture_new, dropped from the cache by the caller, and not read by GX (see the top).
        unsafe { sys::ewii_texture_free(tex) };
    }

    fn write_image(&mut self, tex: *mut Texture, layout: Layout, data: &TextureData) {
        // SAFETY: an RGBA8 texture of `layout`, not read by GX (see the top).
        texture::rgba8(data, layout, unsafe { texels(tex, layout.byte_len()) });
        // SAFETY: as above.
        unsafe { sys::ewii_texture_written(tex) };
    }

    fn write_mask(&mut self, tex: *mut Texture, layout: Layout, mask: &Mask) {
        // SAFETY: an I8 texture of `layout`, not read by GX (see the top).
        texture::mask(mask, layout, unsafe { texels(tex, layout.texels()) });
        // SAFETY: as above.
        unsafe { sys::ewii_texture_written(tex) };
    }

    fn write_glyphs(
        &mut self,
        tex: *mut Texture,
        layout: Layout,
        pixels: &[u8],
        size: u32,
        region: [u32; 4],
    ) {
        // SAFETY: an I8 texture of `layout`, not read by GX (see the top). Only the region's texels are written.
        texture::glyphs(pixels, size, region, layout, unsafe {
            texels(tex, layout.texels())
        });
        // SAFETY: as above.
        unsafe { sys::ewii_texture_written(tex) };
    }
}

pub struct Renderer {
    gx: Gx,
    cache: TextureCache<*mut Texture>,
    frame: Frame,
    vertices: Vec<Vertex>,
    target: Vec2,
    #[cfg(feature = "render3d")]
    scene: crate::render3d::Renderer3d,
}

impl Drop for Renderer {
    fn drop(&mut self) {
        for tex in self.gx.live.drain() {
            // SAFETY: made by ewii_texture_new and still held by a cache; GX is idle between frames.
            unsafe { sys::ewii_texture_free(tex) };
        }
    }
}

impl Renderer {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            gx: Gx::default(),
            cache: TextureCache::default(),
            frame: Frame::default(),
            vertices: Vec::new(),
            target: Vec2::new(width as f32, height as f32),
            #[cfg(feature = "render3d")]
            scene: Default::default(),
        }
    }

    pub fn render(&mut self, engine: &mut Engine) {
        let target = self.target;
        let mut frame = std::mem::take(&mut self.frame);
        draw::collect(engine, target, &mut frame);
        let clear = rgba32(engine.clear_color);
        #[cfg(feature = "render3d")]
        let clear = crate::render3d::clear_color(engine).unwrap_or(clear);
        // SAFETY: closed by ewii_frame_end below.
        unsafe { sys::ewii_frame_begin() };
        self.clear(clear);
        self.cache.begin_frame(&mut self.gx, &engine.assets);
        #[cfg(feature = "render3d")]
        self.scene
            .draw(engine, &mut self.gx, &mut self.cache, target.x / target.y);
        if let Some(ui) = engine.services.get_mut::<Ui>() {
            fit_atlas(ui.glyph_atlas_mut());
            let (paint, atlas) = ui.paint_frame_with_atlas();
            ember_quad2d::ui::collect(paint.list(), target, texture::UI_MAX_SIZE, &mut frame);
            self.cache.upload_glyphs(&mut self.gx, atlas);
        }
        let mut current = None;
        for (batch, quads) in frame.batches() {
            let tex = match batch.source {
                Source::White => None,
                source => match self
                    .cache
                    .get(&mut self.gx, &engine.assets, &frame.masks, source)
                {
                    Some(tex) => Some(tex),
                    None => continue,
                },
            };
            let state = state(&batch, &frame.views[usize::from(batch.view)], target);
            let layout = tex.map_or(texture::layout(1, 1), |(_, layout)| layout);
            let tex = tex.map_or(std::ptr::null_mut(), |(tex, _)| tex);
            match batch.adjust {
                Some(adjust) if !tex.is_null() => {
                    for q in quads {
                        let corners = vertices(q, layout);
                        for pass in console::adjust_passes(adjust, q.colors) {
                            set_state(
                                &mut current,
                                State {
                                    blend: pass.blend,
                                    ..state
                                },
                            );
                            draw_pass(tex, pass, corners);
                        }
                    }
                }
                adjust => {
                    set_state(&mut current, state);
                    self.vertices.clear();
                    self.vertices
                        .extend(quads.iter().flat_map(|q| match adjust {
                            Some(adjust) => vertices(
                                &Quad {
                                    colors: q.colors.map(|c| console::adjusted_color(adjust, c)),
                                    ..*q
                                },
                                layout,
                            ),
                            None => vertices(q, layout),
                        }));
                    for chunk in self.vertices.chunks(QUADS_PER_DRAW * 4) {
                        draw_vertices(tex, read(&batch), None, chunk);
                    }
                }
            }
        }
        // SAFETY: closes the frame begun above.
        unsafe { sys::ewii_frame_end() };
        self.cache.end_frame();
        self.frame = frame;
    }

    fn clear(&mut self, color: u32) {
        let state = State {
            blend: console::BLEND_OPAQUE,
            scissored: 0,
            scissor: [0; 4],
            matrix: console::projection(&IDENTITY, self.target.x, self.target.y),
        };
        // SAFETY: the state lives for the call.
        unsafe { sys::ewii_state(&state) };
        let color = gx_color(color | 0xff00_0000);
        let (w, h) = (self.target.x, self.target.y);
        let corners = [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].map(|(x, y)| Vertex {
            x,
            y,
            color,
            u: 0.0,
            v: 0.0,
        });
        draw_vertices(std::ptr::null_mut(), sys::READ_RGBA, None, &corners);
    }
}

fn fit_atlas(atlas: &mut GlyphAtlas) {
    let config = atlas.config();
    if config.page_size > texture::UI_MAX_SIZE && atlas.pages().is_empty() {
        *atlas = GlyphAtlas::new(AtlasConfig {
            page_size: texture::UI_MAX_SIZE,
            ..config
        });
    }
}

fn set_state(current: &mut Option<State>, state: State) {
    if *current != Some(state) {
        // SAFETY: the state lives for the call.
        unsafe { sys::ewii_state(&state) };
        *current = Some(state);
    }
}

fn draw_vertices(tex: *mut Texture, read: i32, plane: Option<u8>, corners: &[Vertex]) {
    // SAFETY: `tex` is a live texture or null, and the corners (at most QUADS_PER_DRAW quads) live for the call, which
    // copies them into GX's command stream.
    unsafe {
        sys::ewii_draw(
            tex,
            read,
            plane.map_or(0, i32::from),
            corners.as_ptr(),
            (corners.len() / 4) as u32,
        )
    }
}

fn draw_pass(tex: *mut Texture, pass: Pass, mut corners: [Vertex; 4]) {
    let [tl, tr, bl, br] = pass.colors.map(gx_color);
    for (corner, color) in corners.iter_mut().zip([tl, tr, br, bl]) {
        corner.color = color;
    }
    match pass.plane {
        None => draw_vertices(tex, sys::READ_RGBA, None, &corners),
        plane => draw_vertices(tex, sys::READ_CHANNEL, plane, &corners),
    }
}

fn read(batch: &Batch) -> i32 {
    match (batch.source.is_coverage(), batch.blend) {
        (false, _) => sys::READ_RGBA,
        (true, Blend::Premultiplied) => sys::READ_COVERAGE_PREMULTIPLIED,
        (true, _) => sys::READ_COVERAGE,
    }
}

fn state(batch: &Batch, view: &draw::Mat4, target: Vec2) -> State {
    State {
        blend: console::blend_code(batch.blend),
        scissored: u8::from(batch.scissor.is_some()),
        scissor: batch.scissor.unwrap_or_default(),
        matrix: console::projection(view, target.x, target.y),
    }
}
