use std::collections::HashSet;
use std::ops::RangeInclusive;
use std::time::Duration;

use ember_core::ember_gfx::TextureData;
use ember_core::{Engine, Vec2};
use ember_quad2d::cache::{Format, Gpu, TextureCache};
use ember_quad2d::console::{self, Pass};
use ember_quad2d::draw::{self, Batch, Blend, Frame, Source, rgba32};
use ember_quad2d::mask::Mask;
use ember_quad2d::texture::Layout;
use ember_ui::Ui;

use crate::quad::{self, Vertex};
use crate::sys::{self, EwiiuTexture, State};
use crate::texture;

#[derive(Default)]
struct Gx2 {
    texels: Vec<u8>,
    live: HashSet<*mut EwiiuTexture>,
}

impl Gx2 {
    fn write(&mut self, tex: *mut EwiiuTexture, layout: Layout, bytes_per_texel: u32) {
        // SAFETY: a live texture of `layout` that the GPU is not reading (see the top); `texels` holds the full rows.
        unsafe {
            sys::ewiiu_texture_write(
                tex,
                0,
                0,
                layout.width,
                layout.height,
                self.texels.as_ptr(),
                layout.width * bytes_per_texel,
            )
        };
    }
}

impl Gpu for Gx2 {
    type Texture = *mut EwiiuTexture;
    const SIDES: RangeInclusive<u32> = texture::MIN_SIZE..=texture::MAX_SIZE;

    fn create(
        &mut self,
        layout: Layout,
        format: Format,
        linear: bool,
    ) -> Option<*mut EwiiuTexture> {
        let tex = new_texture(
            layout,
            if format == Format::A8 {
                sys::FORMAT_A8
            } else {
                sys::FORMAT_RGBA8
            },
            linear,
        )?;
        self.live.insert(tex);
        Some(tex)
    }

    fn free(&mut self, tex: *mut EwiiuTexture) {
        self.live.remove(&tex);
        // SAFETY: made by ewiiu_texture_new, dropped from the cache by the caller and not read by the GPU (see the top).
        unsafe { sys::ewiiu_texture_free(tex) };
    }

    fn write_image(&mut self, tex: *mut EwiiuTexture, layout: Layout, data: &TextureData) {
        self.texels.resize(layout.byte_len(), 0);
        texture::rgba8(data, layout, &mut self.texels);
        self.write(tex, layout, 4);
    }

    fn write_mask(&mut self, tex: *mut EwiiuTexture, layout: Layout, mask: &Mask) {
        self.texels.resize(layout.texels(), 0);
        texture::mask(mask, layout, &mut self.texels);
        self.write(tex, layout, 1);
    }

    fn write_glyphs(
        &mut self,
        tex: *mut EwiiuTexture,
        _: Layout,
        pixels: &[u8],
        size: u32,
        [x, y, w, h]: [u32; 4],
    ) {
        let from = &pixels[(y * size + x) as usize..];
        // SAFETY: an A8 texture holding the page's region, not read by the GPU (see the top); `from` holds `h` rows of
        // `size` texels from the region's corner.
        unsafe { sys::ewiiu_texture_write(tex, x, y, w, h, from.as_ptr(), size) };
    }
}

pub struct Renderer {
    gx2: Gx2,
    target: Vec2,
    white: (*mut EwiiuTexture, Layout),
    cache: TextureCache<*mut EwiiuTexture>,
    frame: Frame,
    vertices: Vec<Vertex>,
    pub drawn: u64,
    pub waited: Duration,
    warned_full: bool,
    #[cfg(feature = "render3d")]
    scene: Option<crate::render3d::Renderer3d>,
    #[cfg(not(feature = "render3d"))]
    scene_check: Option<u32>,
}

impl Drop for Renderer {
    fn drop(&mut self) {
        for tex in self.gx2.live.drain() {
            // SAFETY: made by ewiiu_texture_new and still held by the cache or as `white`; the GPU is idle between frames.
            unsafe { sys::ewiiu_texture_free(tex) };
        }
    }
}

impl Renderer {
    pub fn new(target: Vec2) -> Option<Self> {
        // SAFETY: once, with GX2 up; ewiiu_gfx_shutdown frees what it takes.
        if !unsafe { sys::ewiiu_draw_init() } {
            return None;
        }
        let mut gx2 = Gx2::default();
        let layout = texture::layout(1, 1);
        let white = gx2.create(layout, Format::Rgba8, false)?;
        gx2.texels = vec![0xff; layout.byte_len()];
        gx2.write(white, layout, 4);
        Some(Self {
            gx2,
            target,
            white: (white, layout),
            cache: TextureCache::default(),
            frame: Frame::default(),
            vertices: Vec::new(),
            drawn: 0,
            waited: Duration::ZERO,
            warned_full: false,
            #[cfg(feature = "render3d")]
            scene: crate::render3d::Renderer3d::new(),
            #[cfg(not(feature = "render3d"))]
            scene_check: Some(0),
        })
    }

    pub fn render(&mut self, engine: &mut Engine, dump: bool) -> Option<Vec<u8>> {
        let mut frame = std::mem::take(&mut self.frame);
        draw::collect(engine, self.target, &mut frame);
        let clear = rgba32(engine.clear_color);
        #[cfg(feature = "render3d")]
        let clear = self
            .scene
            .as_ref()
            .and_then(|_| crate::render3d::clear_color(engine))
            .unwrap_or(clear);
        #[cfg(not(feature = "render3d"))]
        self.warn_scene(engine);
        // SAFETY: closed by ewiiu_frame_end below.
        let waited = unsafe { sys::ewiiu_frame_begin(clear) };
        self.waited = Duration::from_micros(u64::from(waited));
        self.cache.begin_frame(&mut self.gx2, &engine.assets);
        #[cfg(feature = "render3d")]
        if let Some(scene) = &mut self.scene {
            scene.draw(
                engine,
                &mut self.gx2,
                &mut self.cache,
                self.white,
                self.target.x / self.target.y,
            );
        }
        if let Some(ui) = engine.services.get_mut::<Ui>() {
            let (paint, atlas) = ui.paint_frame_with_atlas();
            ember_quad2d::ui::collect(paint.list(), self.target, texture::MAX_SIZE, &mut frame);
            self.cache.upload_glyphs(&mut self.gx2, atlas);
        }
        let mut current = None;
        for (batch, quads) in frame.batches() {
            let (tex, layout) = match (batch.source, batch.adjust) {
                (Source::White, None) => (std::ptr::null_mut(), self.white.1),
                (Source::White, Some(_)) => self.white,
                (source, _) => {
                    match self
                        .cache
                        .get(&mut self.gx2, &engine.assets, &frame.masks, source)
                    {
                        Some(tex) => tex,
                        None => continue,
                    }
                }
            };
            let state = state(&batch, &frame.views[usize::from(batch.view)], self.target);
            let drawn = match batch.adjust {
                None => {
                    set_state(&mut current, state);
                    self.vertices.clear();
                    self.vertices
                        .extend(quads.iter().flat_map(|q| quad::vertices(q, layout)));
                    draw_vertices(tex, read(&batch), 0, &self.vertices)
                }
                Some(adjust) => quads.iter().all(|q| {
                    let vertices = quad::vertices(q, layout);
                    console::adjust_passes(adjust, q.colors).all(|pass| {
                        set_state(
                            &mut current,
                            State {
                                blend: pass.blend,
                                ..state
                            },
                        );
                        draw_pass(tex, pass, vertices)
                    })
                }),
            };
            if !drawn {
                if !std::mem::replace(&mut self.warned_full, true) {
                    log::warn!(
                        "more quads than the frame's vertex memory holds: the rest of the frame is not drawn"
                    );
                }
                break;
            }
            self.drawn += quads.len() as u64;
        }
        let mut pixels = std::ptr::null();
        let (mut width, mut height, mut pitch) = (0, 0, 0);
        // SAFETY: closes the frame begun above; the out pointers live for the call.
        unsafe {
            sys::ewiiu_frame_end(
                if dump {
                    &mut pixels
                } else {
                    std::ptr::null_mut()
                },
                &mut width,
                &mut height,
                &mut pitch,
            )
        };
        self.cache.end_frame();
        self.frame = frame;
        (!pixels.is_null()).then(|| {
            // SAFETY: the shim's readback buffer holds `height` rows of `pitch` R, G, B, A pixels until the next dump.
            let rgba = unsafe { std::slice::from_raw_parts(pixels, (pitch * height * 4) as usize) };
            ember_host::dump::tga(width as u16, height as u16, |x, y| {
                let at = (y * pitch as usize + x) * 4;
                [rgba[at], rgba[at + 1], rgba[at + 2]]
            })
        })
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
                "the game draws a 3D scene, which this build leaves out: build it with tools/wiiu/build-wuhb.sh --render3d"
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
        unsafe { sys::ewiiu_state(&state) };
        *current = Some(state);
    }
}

fn draw_vertices(tex: *mut EwiiuTexture, read: i32, plane: u8, vertices: &[Vertex]) -> bool {
    // SAFETY: `tex` is null or a live texture, and the vertices live for the call, which copies them.
    unsafe {
        sys::ewiiu_draw(
            tex,
            read,
            i32::from(plane),
            vertices.as_ptr(),
            (vertices.len() / 4) as u32,
        )
    }
}

fn draw_pass(tex: *mut EwiiuTexture, pass: Pass, mut vertices: [Vertex; 4]) -> bool {
    for (vertex, color) in vertices.iter_mut().zip(pass.colors) {
        vertex.color = color.to_le_bytes();
    }
    match pass.plane {
        None => draw_vertices(tex, sys::READ_RGBA, 0, &vertices),
        Some(plane) => draw_vertices(tex, sys::READ_PLANE, plane, &vertices),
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

fn new_texture(layout: Layout, format: i32, linear: bool) -> Option<*mut EwiiuTexture> {
    // SAFETY: allocates a texture of power-of-two sides from 8 to 2048 (every layout here is made with Gx2::SIDES).
    let tex =
        unsafe { sys::ewiiu_texture_new(layout.width, layout.height, format, i32::from(linear)) };
    (!tex.is_null()).then_some(tex)
}
