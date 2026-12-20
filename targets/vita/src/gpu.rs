use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::time::{Duration, Instant};

use ember_core::ember_gfx::TextureData;
use ember_core::{Engine, Vec2};
use ember_quad2d::cache::{Format, Gpu, TextureCache};
use ember_quad2d::console::{self, Pass};
use ember_quad2d::draw::{self, Batch, Blend, Frame, Source, rgba32};
use ember_quad2d::mask::Mask;
use ember_quad2d::texture::Layout;
use ember_ui::Ui;

use crate::quad;
use crate::sys::{self, EvTexture, State, Vertex};
use crate::texture;

#[derive(Default)]
struct Gxm {
    channels: HashMap<*mut EvTexture, *mut EvTexture>,
}

impl Gxm {
    fn drop_channels(&mut self, tex: *mut EvTexture) {
        if let Some(planes) = self.channels.remove(&tex) {
            // SAFETY: created by ev_texture_new and not read by the GPU (see the top).
            unsafe { sys::ev_texture_free(planes) };
        }
    }

    fn channels(&mut self, tex: *mut EvTexture, layout: Layout) -> Option<*mut EvTexture> {
        if let Some(&planes) = self.channels.get(&tex) {
            return Some(planes);
        }
        // SAFETY: a live texture from ev_texture_new.
        let linear = unsafe { (*tex).linear } != 0;
        let planes = new_texture(layout, sys::FORMAT_CHANNELS, linear)?;
        // SAFETY: an RGBA8 texture of `layout` and its planes, twice its size; the GPU only reads
        // the one and has not drawn the other.
        unsafe {
            texture::channels(
                texels(tex, layout.byte_len()),
                texels(planes, layout.byte_len() * 2),
            )
        };
        self.channels.insert(tex, planes);
        Some(planes)
    }
}

unsafe fn texels<'a>(tex: *mut EvTexture, len: usize) -> &'a mut [u8] {
    // SAFETY: as the caller promises.
    unsafe { std::slice::from_raw_parts_mut((*tex).data.cast::<u8>(), len) }
}

impl Gpu for Gxm {
    type Texture = *mut EvTexture;
    const SIDES: RangeInclusive<u32> = texture::MIN_SIZE..=texture::MAX_SIZE;

    fn create(&mut self, layout: Layout, format: Format, linear: bool) -> Option<*mut EvTexture> {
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

    fn free(&mut self, tex: *mut EvTexture) {
        self.drop_channels(tex);
        // SAFETY: created by ev_texture_new, dropped from the cache by the caller, and not read by the GPU (see the top).
        unsafe { sys::ev_texture_free(tex) };
    }

    fn write_image(&mut self, tex: *mut EvTexture, layout: Layout, data: &TextureData) {
        self.drop_channels(tex);
        // SAFETY: an RGBA8 texture of `layout`, not read by the GPU (see the top).
        texture::rgba8(data, layout, unsafe { texels(tex, layout.byte_len()) });
    }

    fn write_mask(&mut self, tex: *mut EvTexture, layout: Layout, mask: &Mask) {
        // SAFETY: an A8 texture of `layout`, not read by the GPU (see the top).
        texture::mask(mask, layout, unsafe { texels(tex, layout.texels()) });
    }

    fn write_glyphs(
        &mut self,
        tex: *mut EvTexture,
        layout: Layout,
        pixels: &[u8],
        size: u32,
        region: [u32; 4],
    ) {
        // SAFETY: an A8 texture of `layout`, not read by the GPU (see the top). Only the region's
        // rows are written.
        texture::glyphs(pixels, size, region, layout, unsafe {
            texels(tex, layout.texels())
        });
    }
}

pub struct Renderer {
    gxm: Gxm,
    white: (*mut EvTexture, Layout),
    cache: TextureCache<*mut EvTexture>,
    frame: Frame,
    vertices: Vec<Vertex>,
    pub waited: Duration,
    warned_full: bool,
    warned_planes: bool,
    #[cfg(feature = "render3d")]
    scene: Option<crate::render3d::Renderer3d>,
    #[cfg(not(feature = "render3d"))]
    scene_check: Option<u32>,
}

impl Renderer {
    pub fn new() -> Option<Self> {
        let layout = texture::layout(1, 1);
        let white = new_texture(layout, sys::FORMAT_RGBA8, false)?;
        // SAFETY: an RGBA8 texture of `layout`, not yet drawn.
        unsafe { texels(white, layout.byte_len()) }.fill(0xff);
        Some(Self {
            gxm: Gxm::default(),
            white: (white, layout),
            cache: TextureCache::default(),
            frame: Frame::default(),
            vertices: Vec::new(),
            waited: Duration::ZERO,
            warned_full: false,
            warned_planes: false,
            #[cfg(feature = "render3d")]
            scene: crate::render3d::Renderer3d::new(),
            #[cfg(not(feature = "render3d"))]
            scene_check: Some(0),
        })
    }

    pub fn render(&mut self, engine: &mut Engine) {
        let target = Vec2::new(crate::WINDOW_WIDTH as f32, crate::WINDOW_HEIGHT as f32);
        let mut frame = std::mem::take(&mut self.frame);
        draw::collect(engine, target, &mut frame);
        let clear = rgba32(engine.clear_color);
        #[cfg(feature = "render3d")]
        let clear = self
            .scene
            .as_ref()
            .and_then(|_| crate::render3d::clear_color(engine))
            .unwrap_or(clear);
        #[cfg(not(feature = "render3d"))]
        self.warn_scene(engine);
        let begun = Instant::now();
        // SAFETY: closed by ev_frame_end below; the white texture lives as long as the renderer.
        unsafe { sys::ev_frame_begin(clear, self.white.0) };
        self.waited = begun.elapsed();
        self.cache.begin_frame(&mut self.gxm, &engine.assets);
        #[cfg(feature = "render3d")]
        if let Some(scene) = &mut self.scene {
            scene.draw(
                engine,
                &mut self.gxm,
                &mut self.cache,
                self.white,
                target.x / target.y,
            );
        }
        if let Some(ui) = engine.services.get_mut::<Ui>() {
            let (paint, atlas) = ui.paint_frame_with_atlas();
            ember_quad2d::ui::collect(paint.list(), target, texture::MAX_SIZE, &mut frame);
            self.cache.upload_glyphs(&mut self.gxm, atlas);
        }
        let mut current = None;
        'draw: for (batch, quads) in frame.batches() {
            let tex = match batch.source {
                Source::White => Some(self.white),
                source => self
                    .cache
                    .get(&mut self.gxm, &engine.assets, &frame.masks, source),
            };
            let Some((tex, layout)) = tex else { continue };
            let state = state(&batch, &frame.views[usize::from(batch.view)], target);
            let drawn = match batch.adjust {
                None => {
                    set_state(&mut current, state);
                    self.vertices.clear();
                    self.vertices
                        .extend(quads.iter().flat_map(|q| quad::vertices(q, layout)));
                    draw_vertices(tex, read(&batch), None, &self.vertices)
                }
                Some(adjust) => {
                    let planes = self.gxm.channels(tex, layout).or_else(|| {
                        self.cache.free_unused(&mut self.gxm, &engine.assets);
                        self.gxm.channels(tex, layout)
                    });
                    match planes {
                        Some(planes) => quads.iter().all(|q| {
                            let vertices = quad::vertices(q, layout);
                            console::adjust_passes(adjust, q.colors).all(|pass| {
                                set_state(
                                    &mut current,
                                    State {
                                        blend: pass.blend,
                                        ..state
                                    },
                                );
                                draw_pass(tex, planes, pass, vertices)
                            })
                        }),
                        None => {
                            if !std::mem::replace(&mut self.warned_planes, true) {
                                log::warn!(
                                    "out of GPU memory for a colour-adjusted texture's channel planes: its sprites are not drawn until they fit"
                                );
                            }
                            true
                        }
                    }
                }
            };
            if !drawn {
                if !std::mem::replace(&mut self.warned_full, true) {
                    log::warn!(
                        "more quads than the frame's vertex memory holds: the rest of the frame is not drawn"
                    );
                }
                break 'draw;
            }
        }
        let ended = Instant::now();
        // SAFETY: closes the frame begun above.
        unsafe { sys::ev_frame_end() };
        self.waited += ended.elapsed();
        self.cache.end_frame();
        self.frame = frame;
    }

    #[cfg(not(feature = "render3d"))]
    fn warn_scene(&mut self, engine: &Engine) {
        let Some(frames) = &mut self.scene_check else {
            return;
        };
        if *frames > 0 {
            *frames -= 1;
        } else if engine
            .services
            .get::<ember_core::ember_gfx::Frame3d>()
            .is_some_and(|f| f.active)
        {
            log::warn!(
                "the game draws a 3D scene, which this build leaves out: build it with tools/vita/build-vpk.sh --render3d"
            );
            self.scene_check = None;
        } else {
            *frames = 59;
        }
    }
}

fn set_state(current: &mut Option<State>, state: State) {
    if *current != Some(state) {
        // SAFETY: the state lives for the call.
        unsafe { sys::ev_state(&state) };
        *current = Some(state);
    }
}

fn draw_vertices(tex: *mut EvTexture, read: i32, plane: Option<u8>, vertices: &[Vertex]) -> bool {
    vertices.chunks(16384 * 4).all(|chunk| {
        // SAFETY: `tex` is a live texture and the vertices live for the call, which copies them.
        unsafe {
            sys::ev_draw(
                tex,
                read,
                plane.map_or(0, i32::from),
                chunk.as_ptr(),
                (chunk.len() / 4) as u32,
            ) != 0
        }
    })
}

fn draw_pass(
    tex: *mut EvTexture,
    planes: *mut EvTexture,
    pass: Pass,
    mut vertices: [Vertex; 4],
) -> bool {
    for (vertex, color) in vertices.iter_mut().zip(pass.colors) {
        vertex.color = color;
    }
    match pass.plane {
        None => draw_vertices(tex, sys::READ_RGBA, None, &vertices),
        plane => draw_vertices(planes, sys::READ_CHANNEL, plane, &vertices),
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
        wvp: console::projection(view, target.x, target.y),
    }
}

fn new_texture(layout: Layout, format: i32, linear: bool) -> Option<*mut EvTexture> {
    // SAFETY: allocates a texture of power-of-two sides from 8 to 2048 (every layout here is made with Gxm::SIDES).
    let tex = unsafe {
        sys::ev_texture_new(
            layout.width as u16,
            layout.height as u16,
            format,
            i32::from(linear),
        )
    };
    (!tex.is_null()).then_some(tex)
}
