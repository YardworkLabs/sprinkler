use std::collections::HashMap;
use std::ops::RangeInclusive;

use ember_core::ember_gfx::TextureData;
use ember_core::{Engine, Vec2};
use ember_quad2d::cache::{Format, Gpu, TextureCache};
use ember_quad2d::console::{self, Pass};
use ember_quad2d::draw::{self, Batch, Blend, Frame, Source, rgba32};
use ember_quad2d::mask::Mask;
use ember_quad2d::texture::Layout;
use ember_text::AtlasConfig;
use ember_ui::{GlyphAtlas, Ui};

use crate::quad;
use crate::sys::{self, EpTexture, State, Vertex};
use crate::texture;

#[derive(Default)]
struct Ge {
    premultiplied: HashMap<*mut EpTexture, *mut EpTexture>,
}

impl Ge {
    fn drop_premultiplied(&mut self, tex: *mut EpTexture) {
        if let Some(copy) = self.premultiplied.remove(&tex) {
            // SAFETY: created by ep_texture_new and not read by the GE, which finished the last frame in ep_frame_end.
            unsafe { sys::ep_texture_free(copy) };
        }
    }

    fn premultiplied(&mut self, tex: *mut EpTexture, layout: Layout) -> Option<*mut EpTexture> {
        if let Some(&copy) = self.premultiplied.get(&tex) {
            return Some(copy);
        }
        // SAFETY: a live texture from ep_texture_new.
        let linear = unsafe { (*tex).linear } != 0;
        let copy = new_texture(layout, sys::FORMAT_RGBA8, linear)?;
        // SAFETY: two live textures from ep_texture_new; the GE only reads the one and has not drawn the
        // other.
        unsafe {
            texture::premultiply(texels(tex), texels(copy));
            sys::ep_texture_written(copy);
        }
        self.premultiplied.insert(tex, copy);
        Some(copy)
    }
}

unsafe fn texels<'a>(tex: *mut EpTexture) -> &'a mut [u8] {
    // SAFETY: the caller's: a live texture from ep_texture_new, whose data holds width * height texels
    // of its format.
    unsafe {
        let t = &*tex;
        let texel = if i32::from(t.format) == sys::FORMAT_A8 {
            1
        } else {
            4
        };
        std::slice::from_raw_parts_mut(
            t.data.cast::<u8>(),
            usize::from(t.width) * usize::from(t.height) * texel,
        )
    }
}

impl Gpu for Ge {
    type Texture = *mut EpTexture;
    const SIDES: RangeInclusive<u32> = texture::MIN_SIZE..=texture::MAX_SIZE;

    fn create(&mut self, layout: Layout, format: Format, linear: bool) -> Option<*mut EpTexture> {
        new_texture(
            layout,
            if format == Format::A8 {
                sys::FORMAT_A8
            } else {
                sys::FORMAT_RGBA8
            },
            linear,
        )
    }

    fn free(&mut self, tex: *mut EpTexture) {
        self.drop_premultiplied(tex);
        // SAFETY: created by ep_texture_new, dropped from the cache by the caller, and not read by the GE, which finished the last frame in ep_frame_end.
        unsafe { sys::ep_texture_free(tex) };
    }

    fn write_image(&mut self, tex: *mut EpTexture, layout: Layout, data: &TextureData) {
        self.drop_premultiplied(tex);
        // SAFETY: a live texture, not read by the GE, which finished the last frame in ep_frame_end.
        texture::rgba8(data, layout, unsafe { texels(tex) });
        // SAFETY: a live texture from ep_texture_new.
        unsafe { sys::ep_texture_written(tex) };
    }

    fn write_mask(&mut self, tex: *mut EpTexture, layout: Layout, mask: &Mask) {
        // SAFETY: a live texture, not read by the GE, which finished the last frame in ep_frame_end.
        texture::mask(mask, layout, unsafe { texels(tex) });
        // SAFETY: a live texture from ep_texture_new.
        unsafe { sys::ep_texture_written(tex) };
    }

    fn write_glyphs(
        &mut self,
        tex: *mut EpTexture,
        layout: Layout,
        pixels: &[u8],
        size: u32,
        region: [u32; 4],
    ) {
        // SAFETY: a live texture, not read by the GE, which finished the last frame in ep_frame_end.
        texture::glyphs(pixels, size, region, layout, unsafe { texels(tex) });
        // SAFETY: a live texture from ep_texture_new.
        unsafe { sys::ep_texture_written(tex) };
    }
}

pub struct Renderer {
    ge: Ge,
    cache: TextureCache<*mut EpTexture>,
    frame: Frame,
    vertices: Vec<Vertex>,
    warned_full: bool,
    warned_copy: bool,
    #[cfg(feature = "render3d")]
    scene: crate::render3d::Renderer3d,
}

impl Renderer {
    pub fn new() -> Self {
        Self {
            ge: Ge::default(),
            cache: TextureCache::default(),
            frame: Frame::default(),
            vertices: Vec::new(),
            warned_full: false,
            warned_copy: false,
            #[cfg(feature = "render3d")]
            scene: crate::render3d::Renderer3d::new(),
        }
    }

    pub fn render(&mut self, engine: &mut Engine) {
        let target = Vec2::new(crate::WINDOW_WIDTH as f32, crate::WINDOW_HEIGHT as f32);
        let mut frame = std::mem::take(&mut self.frame);
        draw::collect(engine, target, &mut frame);
        #[cfg(feature = "render3d")]
        let clear =
            crate::render3d::clear_color(engine).unwrap_or_else(|| rgba32(engine.clear_color));
        #[cfg(not(feature = "render3d"))]
        let clear = rgba32(engine.clear_color);
        // SAFETY: closed by ep_frame_end below.
        unsafe { sys::ep_frame_begin(clear) };
        self.cache.begin_frame(&mut self.ge, &engine.assets);
        #[cfg(feature = "render3d")]
        self.scene.draw(engine, &mut self.ge, &mut self.cache);
        if let Some(ui) = engine.services.get_mut::<Ui>() {
            fit_atlas(ui.glyph_atlas_mut());
            let (paint, atlas) = ui.paint_frame_with_atlas();
            ember_quad2d::ui::collect(paint.list(), target, texture::MAX_SIZE, &mut frame);
            self.cache.upload_glyphs(&mut self.ge, atlas);
        }
        let mut current = None;
        'draw: for (batch, quads) in frame.batches() {
            let tex = match batch.source {
                Source::White => None,
                source => match self
                    .cache
                    .get(&mut self.ge, &engine.assets, &frame.masks, source)
                {
                    Some(tex) => Some(tex),
                    None => continue,
                },
            };
            let state = state(&batch, &frame.views[usize::from(batch.view)], target);
            let layout = tex.map_or(texture::layout(1, 1), |(_, layout)| layout);
            let tex = tex.map_or(std::ptr::null_mut(), |(tex, _)| tex);
            let drawn = match batch.adjust {
                Some(adjust) if !tex.is_null() => {
                    let copy = self.ge.premultiplied(tex, layout).or_else(|| {
                        self.cache.free_unused(&mut self.ge, &engine.assets);
                        self.ge.premultiplied(tex, layout)
                    });
                    match copy {
                        Some(copy) => quads.iter().all(|q| {
                            let vertices = quad::vertices(q, layout);
                            console::adjust_passes(adjust, q.colors).all(|pass| {
                                set_state(
                                    &mut current,
                                    State {
                                        blend: pass.blend,
                                        ..state
                                    },
                                );
                                draw_pass(tex, copy, pass, vertices)
                            })
                        }),
                        None => {
                            if !std::mem::replace(&mut self.warned_copy, true) {
                                log::warn!(
                                    "out of memory for a colour-adjusted texture's premultiplied copy: its sprites are not drawn until it fits"
                                );
                            }
                            true
                        }
                    }
                }
                adjust => {
                    set_state(&mut current, state);
                    self.vertices.clear();
                    self.vertices.extend(quads.iter().flat_map(|q| {
                        let mut corners = quad::vertices(q, layout);
                        if let Some(adjust) = adjust {
                            for corner in &mut corners {
                                corner.color = console::adjusted_color(adjust, corner.color);
                            }
                        }
                        corners
                    }));
                    draw_vertices(tex, read(&batch), None, &self.vertices)
                }
            };
            if !drawn {
                if !std::mem::replace(&mut self.warned_full, true) {
                    log::warn!(
                        "more quads than the frame's display list holds: the rest of the frame is not drawn"
                    );
                }
                break 'draw;
            }
        }
        // SAFETY: closes the frame begun above.
        unsafe { sys::ep_frame_end() };
        self.cache.end_frame();
        self.frame = frame;
    }
}

fn fit_atlas(atlas: &mut GlyphAtlas) {
    let config = atlas.config();
    if config.page_size > texture::MAX_SIZE {
        *atlas = GlyphAtlas::new(AtlasConfig {
            page_size: texture::MAX_SIZE,
            ..config
        });
    }
}

fn set_state(current: &mut Option<State>, state: State) {
    if *current != Some(state) {
        // SAFETY: the state lives for the call.
        unsafe { sys::ep_state(&state) };
        *current = Some(state);
    }
}

fn draw_vertices(tex: *mut EpTexture, read: i32, plane: Option<u8>, vertices: &[Vertex]) -> bool {
    // SAFETY: `tex` is a live texture or null, and the vertices live for the call, which copies them.
    unsafe {
        sys::ep_draw(
            tex,
            read,
            plane.map_or(0, i32::from),
            vertices.as_ptr(),
            (vertices.len() / 4) as u32,
        ) != 0
    }
}

fn draw_pass(
    tex: *mut EpTexture,
    copy: *mut EpTexture,
    pass: Pass,
    mut vertices: [Vertex; 4],
) -> bool {
    for (vertex, color) in vertices.iter_mut().zip(pass.colors) {
        vertex.color = color;
    }
    match pass.plane {
        None => draw_vertices(tex, sys::READ_RGBA, None, &vertices),
        plane => draw_vertices(copy, sys::READ_CHANNEL, plane, &vertices),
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

fn new_texture(layout: Layout, format: i32, linear: bool) -> Option<*mut EpTexture> {
    if !Ge::SIDES.contains(&layout.width) || !Ge::SIDES.contains(&layout.height) {
        return None;
    }
    let (width, height) = (
        u16::try_from(layout.width).ok()?,
        u16::try_from(layout.height).ok()?,
    );
    // SAFETY: allocates a texture whose sides ep_texture_new checks.
    let tex = unsafe { sys::ep_texture_new(width, height, format, i32::from(linear)) };
    (!tex.is_null()).then_some(tex)
}
