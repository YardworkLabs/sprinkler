use std::ops::{Range, RangeInclusive};
use std::path::Path;
use std::time::{Duration, Instant};

use ember_core::ember_gfx::{GpuPreparations, SecondScreen, TextureData};
use ember_core::{Engine, Vec2};
use ember_quad2d::console;
use ember_quad2d::draw::{self, Adjust, Batch, Frame, Mat4, Quad, Source, rgba32};
use ember_quad2d::mask::Mask;
use ember_quad2d::texture::{Layout, Tiles, rgba8};
use ember_ui::Ui;

use crate::cache::{Filtering, Format, Gpu, TextureCache};
use crate::citro::CitroQuad;
use crate::second_screen::Shown;
use crate::sys::{self, C3dTex, State};
use crate::{cooked, texture};

const LINEAR_RESERVE: usize = 1 << 20;
const COOKED_SLICE: usize = 32 << 10;

struct Pica(cooked::Stream);

impl Gpu for Pica {
    type Texture = *mut C3dTex;
    const SIDES: RangeInclusive<u32> = texture::MIN_SIZE..=texture::MAX_SIZE;

    fn create(
        &mut self,
        layout: Layout,
        format: Format,
        filtering: Filtering,
    ) -> Option<*mut C3dTex> {
        new_texture(layout, filtering, format)
    }

    fn free(&mut self, tex: *mut C3dTex) {
        // SAFETY: created by e3ds_texture_new, dropped from the cache by the caller, and not read by the GPU (see the top).
        unsafe { sys::e3ds_texture_free(tex) };
    }

    fn image(&self, data: &TextureData) -> Option<(Layout, Format)> {
        match cooked::header(data) {
            Some(header) => Some((cooked::layout(&header), texture::format(header.format))),
            None => rgba8(data).then(|| {
                (
                    texture::layout(data.width, data.height),
                    texture::upload_format(
                        data,
                        matches!(option_env!("EMBER_3DS_16BIT_IMAGES"), Some("1")),
                    ),
                )
            }),
        }
    }

    fn tiles(&self, data: &TextureData) -> Option<Tiles> {
        cooked::tiles(&cooked::header(data)?)
    }

    fn slice(&self, data: &TextureData, layout: Layout, format: Format) -> usize {
        if cooked::header(data).is_some() {
            COOKED_SLICE
        } else {
            layout.width as usize * 8 * format.texel_bytes()
        }
    }

    fn write_image(
        &mut self,
        tex: *mut C3dTex,
        layout: Layout,
        format: Format,
        data: &TextureData,
        tile: u32,
        bytes: Range<usize>,
    ) -> bool {
        // SAFETY: the texture holds `layout` in `format`. The GPU is not reading it: the frame began once the last one was
        // drawn, and its own commands are not submitted yet.
        let texels = unsafe {
            std::slice::from_raw_parts_mut(
                sys::e3ds_texture_data(tex).cast::<u8>(),
                layout.texels() * format.texel_bytes(),
            )
        };
        let written = match cooked::header(data) {
            Some(header) => self
                .0
                .read(
                    Path::new(crate::ASSET_ROOT),
                    &header,
                    tile,
                    bytes.start,
                    &mut texels[bytes.clone()],
                )
                .inspect_err(|e| log::warn!("{}: {e}", header.texels))
                .is_ok(),
            None => {
                let row = |at: usize| (at / (layout.width as usize * format.texel_bytes())) as u32;
                let rows = row(bytes.start)..row(bytes.end);
                texture::tile_image(data, layout, format, rows, texels);
                true
            }
        };
        if bytes.end == texels.len() {
            // SAFETY: as above.
            unsafe { sys::e3ds_texture_flush(tex) };
        }
        written
    }

    fn write_mask(&mut self, tex: *mut C3dTex, layout: Layout, mask: &Mask) {
        // SAFETY: the texture holds one byte a texel for `layout`, and the GPU is not reading it (see the top).
        unsafe {
            texture::tile_mask(
                mask,
                layout,
                std::slice::from_raw_parts_mut(
                    sys::e3ds_texture_data(tex).cast::<u8>(),
                    layout.texels(),
                ),
            );
            sys::e3ds_texture_flush(tex);
        }
    }

    fn room(&self, bytes: usize) -> bool {
        // SAFETY: reads libctru's linear allocator; nothing else allocates from it on another thread.
        unsafe { sys::linearSpaceFree() as usize >= bytes + LINEAR_RESERVE }
    }

    fn write_glyphs(
        &mut self,
        tex: *mut C3dTex,
        layout: Layout,
        pixels: &[u8],
        size: u32,
        region: [u32; 4],
    ) {
        // SAFETY: as in `write_mask`; the page's side is a power of two the layout keeps.
        unsafe {
            let texels = std::slice::from_raw_parts_mut(
                sys::e3ds_texture_data(tex).cast::<u8>(),
                layout.texels(),
            );
            texture::tile_a8(pixels, size, region, layout, texels);
            sys::e3ds_texture_flush(tex);
        }
    }
}

enum Bound {
    Whole(*mut C3dTex, Layout),
    Tiles(u64, Tiles),
}

pub struct Renderer {
    gpu: Pica,
    white: (*mut C3dTex, Layout),
    cache: TextureCache<*mut C3dTex>,
    frame: Frame,
    second: Frame,
    shown: Option<Shown>,
    pieces: Vec<(u32, Quad)>,
    warned_full: bool,
    pub frame_wait: Duration,
    pub second_time: Option<Duration>,
    pub second_used: bool,
    #[cfg(feature = "render3d")]
    scene: Option<crate::render3d::Renderer3d>,
    #[cfg(not(feature = "render3d"))]
    scene_check: Option<u32>,
}

impl Renderer {
    pub fn new() -> Option<Self> {
        let layout = texture::layout(1, 1);
        let white = new_texture(layout, Filtering::NEAREST, Format::Rgba8)?;
        // SAFETY: C3D_TexInit allocated `byte_len` bytes of RGBA8 texels for this layout.
        unsafe {
            std::ptr::write_bytes(
                sys::e3ds_texture_data(white).cast::<u8>(),
                0xff,
                layout.byte_len(),
            );
            sys::e3ds_texture_flush(white);
        }
        Some(Self {
            white: (white, layout),
            gpu: Pica(cooked::Stream::default()),
            cache: texture_cache(),
            frame: Frame::default(),
            second: Frame::default(),
            shown: None,
            pieces: Vec::new(),
            warned_full: false,
            frame_wait: Duration::ZERO,
            second_time: None,
            second_used: false,
            #[cfg(feature = "render3d")]
            scene: crate::render3d::Renderer3d::new(),
            #[cfg(not(feature = "render3d"))]
            scene_check: Some(0),
        })
    }

    pub fn log_textures(&mut self) {
        let ((resident, budget), peak) = (self.cache.resident(), self.cache.take_peak());
        let budget = match budget {
            usize::MAX => String::new(),
            bytes => format!(", budget {} KiB", bytes >> 10),
        };
        log::info!(
            "textures: {} KiB in use, peak {} KiB{budget}",
            resident >> 10,
            peak >> 10
        );
    }

    pub fn render(&mut self, engine: &mut Engine) {
        let target = Vec2::new(crate::WINDOW_WIDTH as f32, crate::WINDOW_HEIGHT as f32);
        let mut frame = std::mem::take(&mut self.frame);
        draw::collect(engine, target, &mut frame);
        let clear = rgba32(engine.clear_color);
        #[cfg(feature = "render3d")]
        let top = self
            .scene
            .as_ref()
            .and_then(|_| crate::render3d::clear_color(engine))
            .unwrap_or(clear);
        #[cfg(not(feature = "render3d"))]
        let top = {
            self.warn_scene(engine);
            clear
        };
        #[cfg(feature = "render3d")]
        if let Some(scene) = &mut self.scene {
            scene.prepare(engine, &self.gpu);
        }
        let wait = Instant::now();
        // SAFETY: plain citro3d calls, closed by frame_end below.
        unsafe { sys::e3ds_frame_begin(top, self.white.0) };
        self.frame_wait = wait.elapsed();
        self.cache.begin_frame(&mut self.gpu, &engine.assets);
        #[cfg(feature = "render3d")]
        if let Some(scene) = &mut self.scene {
            scene.draw(engine, &mut self.gpu, &mut self.cache, self.white.0);
            scene.release_meshes(&mut engine.assets);
        }
        if let Some(ui) = engine.services.get_mut::<Ui>() {
            let (paint, atlas) = ui.paint_frame_with_atlas();
            ember_quad2d::ui::collect(paint.list(), target, texture::MAX_SIZE, &mut frame);
            self.cache.upload_glyphs(&mut self.gpu, atlas);
        }
        self.draw(engine, &frame);
        let quads = engine
            .services
            .get::<SecondScreen>()
            .map_or(&[][..], |screen| &screen.quads);
        self.second_used = !quads.is_empty();
        self.second_time = None;
        // SAFETY: a plain flag read and clear in the shim.
        if unsafe { sys::e3ds_take_resumed() } != 0 {
            self.shown = None;
        }
        let revision = |id| engine.assets.textures.revision(id);
        if !self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.shows(clear, quads, revision))
        {
            let start = Instant::now();
            let mut second = std::mem::take(&mut self.second);
            draw::collect_second(engine, &mut second);
            // SAFETY: inside the frame begun above.
            unsafe { sys::e3ds_second_begin(clear) };
            self.shown = self
                .draw(engine, &second)
                .then(|| Shown::new(clear, quads, revision));
            self.second = second;
            self.second_time = Some(start.elapsed());
        }
        // SAFETY: closes the frame begun above.
        unsafe { sys::e3ds_frame_end() };
        self.cache.end_frame();
        self.frame = frame;
        settle_preparations(engine);
    }

    fn draw(&mut self, engine: &Engine, frame: &Frame) -> bool {
        let mut complete = true;
        let mut current = None;
        'draw: for (batch, quads) in frame.batches() {
            let bound = match (
                batch.source,
                self.cache.tiles(&self.gpu, &engine.assets, batch.source),
            ) {
                (Source::Texture(id), Some(tiles)) => Bound::Tiles(id, tiles),
                (Source::White, _) => Bound::Whole(self.white.0, self.white.1),
                (source, _) => {
                    match self
                        .cache
                        .get(&mut self.gpu, &engine.assets, &frame.masks, source)
                    {
                        Some((tex, layout)) => Bound::Whole(tex, layout),
                        None => {
                            complete = false;
                            continue;
                        }
                    }
                }
            };
            let state = state(&batch, &frame.views);
            if current != Some(state) {
                // SAFETY: the state lives for the call; the shim flushes the draws before it first.
                unsafe { sys::e3ds_state(&state) };
                current = Some(state);
            }
            for quad in quads {
                let drawn = match bound {
                    Bound::Whole(tex, layout) => draw_quad(tex, quad, layout),
                    Bound::Tiles(id, tiles) => {
                        self.pieces.clear();
                        tiles.split(quad, &mut self.pieces);
                        self.pieces.iter().all(|(tile, piece)| {
                            match self.cache.tile(&mut self.gpu, &engine.assets, id, *tile) {
                                Some((tex, layout)) => draw_quad(tex, piece, layout),
                                None => {
                                    complete = false;
                                    true
                                }
                            }
                        })
                    }
                };
                if !drawn {
                    complete = false;
                    if !std::mem::replace(&mut self.warned_full, true) {
                        log::warn!(
                            "more than citro2d's object limit in one frame: the rest of the frame is not drawn"
                        );
                    }
                    break 'draw;
                }
            }
        }
        complete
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
                "the game draws a 3D scene, which this build leaves out: build it with tools/3ds/build-3dsx.sh --render3d"
            );
            self.scene_check = None;
        } else {
            *frames = 59;
        }
    }
}

fn settle_preparations(engine: &mut Engine) {
    let Some(requests) = engine.services.get_mut::<GpuPreparations>() else {
        return;
    };
    if !requests.has_queued() {
        return;
    }
    while let Some(id) = requests.pipeline_request() {
        if let Some(variant) = requests.variant_request() {
            requests.prepare_variants(variant, || 0, |_| true);
        }
        requests.finish_pipelines(id, true);
    }
    for completion in requests
        .prepare(true, &engine.assets, || 0, |_| Some(true))
        .completions
    {
        completion.finish();
    }
}

fn texture_cache() -> TextureCache<*mut C3dTex> {
    let mut cache = TextureCache::default();
    if let Some(kib) =
        option_env!("EMBER_3DS_TEXTURE_BUDGET_KIB").and_then(|kib| kib.parse::<usize>().ok())
    {
        cache.set_budget(kib << 10);
    }
    cache
}

fn state(batch: &Batch, views: &[Mat4]) -> State {
    let (combine, adjust) = match batch.adjust {
        Some(adjust) => (sys::COMBINE_ADJUST, adjust),
        None if batch.source.is_coverage() => (
            sys::COMBINE_COVERAGE,
            Adjust {
                add: 0,
                sub: 0,
                saturation: 0,
            },
        ),
        None => (
            sys::COMBINE_TINT,
            Adjust {
                add: 0,
                sub: 0,
                saturation: 0,
            },
        ),
    };
    State {
        blend: console::blend_code(batch.blend),
        combine,
        saturation: adjust.saturation,
        scissored: u8::from(batch.scissor.is_some()),
        add: adjust.add,
        sub: adjust.sub,
        scissor: batch.scissor.unwrap_or_default(),
        view: views[usize::from(batch.view)],
    }
}

fn draw_quad(tex: *mut C3dTex, quad: &Quad, layout: Layout) -> bool {
    // SAFETY: `tex` is a live texture and the quad lives for the call.
    unsafe { sys::e3ds_draw(tex, &CitroQuad::new(quad, layout)) != 0 }
}

fn new_texture(layout: Layout, filtering: Filtering, format: Format) -> Option<*mut C3dTex> {
    // SAFETY: allocates a texture of power-of-two sides from 8 to 1024 (every layout here is made with Pica::SIDES).
    let (magnify, minify) = (i32::from(filtering.magnify), i32::from(filtering.minify));
    let tex = unsafe {
        sys::e3ds_texture_new(
            layout.width as u16,
            layout.height as u16,
            magnify,
            minify,
            texture::gpu_format(format),
        )
    };
    (!tex.is_null()).then_some(tex)
}
