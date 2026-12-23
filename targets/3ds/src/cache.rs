use std::collections::{HashMap, VecDeque};
use std::ops::{Range, RangeInclusive};

use ember_core::AssetStore;
use ember_core::ember_gfx::{Filter, TextureData, TextureId};
use ember_ui::GlyphAtlas;

use ember_quad2d::draw::Source;
use ember_quad2d::mask::Mask;
use ember_quad2d::texture::{Layout, Tiles, rgba8};

pub const EVICT_EVERY_FRAMES: u64 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Rgba8,
    A8,
    Rgba4,
    Rgba5551,
    Rgb565,
}

impl Format {
    pub fn texel_bytes(self) -> usize {
        match self {
            Format::Rgba8 => 4,
            Format::A8 => 1,
            Format::Rgba4 | Format::Rgba5551 | Format::Rgb565 => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Filtering {
    pub magnify: bool,
    pub minify: bool,
}

impl Filtering {
    pub const LINEAR: Filtering = Filtering {
        magnify: true,
        minify: true,
    };
    pub const NEAREST: Filtering = Filtering {
        magnify: false,
        minify: false,
    };
}

pub trait Gpu {
    type Texture: Copy;
    const SIDES: RangeInclusive<u32>;

    fn create(
        &mut self,
        layout: Layout,
        format: Format,
        filtering: Filtering,
    ) -> Option<Self::Texture>;
    fn free(&mut self, texture: Self::Texture);

    fn image(&self, data: &TextureData) -> Option<(Layout, Format)> {
        rgba8(data).then(|| {
            (
                Layout::for_image(data.width, data.height, Self::SIDES),
                Format::Rgba8,
            )
        })
    }

    fn tiles(&self, _data: &TextureData) -> Option<Tiles> {
        None
    }

    fn slice(&self, data: &TextureData, layout: Layout, format: Format) -> usize;
    fn write_image(
        &mut self,
        texture: Self::Texture,
        layout: Layout,
        format: Format,
        data: &TextureData,
        tile: u32,
        bytes: Range<usize>,
    ) -> bool;
    fn write_mask(&mut self, texture: Self::Texture, layout: Layout, mask: &Mask);
    fn write_glyphs(
        &mut self,
        texture: Self::Texture,
        layout: Layout,
        pixels: &[u8],
        size: u32,
        region: [u32; 4],
    );

    fn room(&self, _bytes: usize) -> bool {
        true
    }
}

#[derive(Clone, Copy)]
struct Upload<T> {
    texture: T,
    layout: Layout,
    format: Format,
    filtering: Filtering,
}

impl<T> Upload<T> {
    fn bytes(&self) -> usize {
        self.layout.texels() * self.format.texel_bytes()
    }
}

struct Cached<T> {
    upload: Option<Upload<T>>,
    written: usize,
    revision: u64,
    used: u64,
}

struct CachedMask<T> {
    texture: T,
    layout: Layout,
    used: u64,
}

pub struct TextureCache<T> {
    textures: HashMap<(u64, u32), Cached<T>>,
    unfinished: VecDeque<(u64, u32)>,
    glyph_pages: Vec<Option<(T, Layout)>>,
    masks: HashMap<Mask, CachedMask<T>>,
    frames: u64,
    warned_glyphs: bool,
    budget: usize,
    resident: usize,
    peak: usize,
}

impl<T> Default for TextureCache<T> {
    fn default() -> Self {
        Self {
            textures: HashMap::new(),
            unfinished: VecDeque::new(),
            glyph_pages: Vec::new(),
            masks: HashMap::new(),
            frames: 0,
            warned_glyphs: false,
            budget: usize::MAX,
            resident: 0,
            peak: 0,
        }
    }
}

impl<T: Copy> TextureCache<T> {
    pub fn set_budget(&mut self, bytes: usize) {
        self.budget = bytes;
    }

    pub fn resident(&self) -> (usize, usize) {
        (self.resident, self.budget)
    }

    pub fn take_peak(&mut self) -> usize {
        std::mem::replace(&mut self.peak, self.resident)
    }

    pub fn begin_frame<G: Gpu<Texture = T>>(&mut self, gpu: &mut G, assets: &AssetStore) {
        if self.frames.is_multiple_of(EVICT_EVERY_FRAMES) {
            self.evict(gpu, assets);
        }
    }

    pub fn end_frame(&mut self) {
        self.frames += 1;
    }

    pub fn get<G: Gpu<Texture = T>>(
        &mut self,
        gpu: &mut G,
        assets: &AssetStore,
        masks: &[Mask],
        source: Source,
    ) -> Option<(T, Layout)> {
        match source {
            Source::White => None,
            Source::Texture(id) => self.tile(gpu, assets, id, 0),
            Source::Glyphs(page) => self.glyph_pages.get(page as usize).copied().flatten(),
            Source::Mask(index) => masks
                .get(index as usize)
                .and_then(|mask| self.mask(gpu, mask)),
        }
    }

    pub fn tiles<G: Gpu<Texture = T>>(
        &self,
        gpu: &G,
        assets: &AssetStore,
        source: Source,
    ) -> Option<Tiles> {
        let Source::Texture(id) = source else {
            return None;
        };
        gpu.tiles(assets.textures.get(TextureId(id))?)
    }

    pub fn tile<G: Gpu<Texture = T>>(
        &mut self,
        gpu: &mut G,
        assets: &AssetStore,
        id: u64,
        tile: u32,
    ) -> Option<(T, Layout)> {
        self.load(gpu, assets, id, tile, true)
    }

    pub fn warm<G: Gpu<Texture = T>>(
        &mut self,
        gpu: &mut G,
        assets: &AssetStore,
        id: u64,
        tile: u32,
    ) -> Option<(T, Layout)> {
        self.load(gpu, assets, id, tile, false)
    }

    pub fn advance<G: Gpu<Texture = T>>(
        &mut self,
        gpu: &mut G,
        assets: &AssetStore,
        mut more: impl FnMut() -> bool,
    ) {
        while let Some(&key) = self.unfinished.front() {
            let id = TextureId(key.0);
            let left = self
                .textures
                .get(&key)
                .filter(|c| c.revision == assets.textures.revision(id))
                .and_then(|c| c.upload.filter(|u| c.written < u.bytes()));
            let (Some(upload), Some(data)) = (left, assets.textures.get(id)) else {
                self.unfinished.pop_front();
                continue;
            };
            let slice = gpu.slice(data, upload.layout, upload.format);
            self.write(gpu, data, key, slice);
            if !more() {
                break;
            }
        }
    }

    fn write<G: Gpu<Texture = T>>(
        &mut self,
        gpu: &mut G,
        data: &TextureData,
        key: (u64, u32),
        len: usize,
    ) -> bool {
        let Some((cached, upload)) = self
            .textures
            .get_mut(&key)
            .and_then(|c| c.upload.map(|upload| (c, upload)))
        else {
            return false;
        };
        let end = upload.bytes().min(cached.written + len);
        let bytes = cached.written..end;
        if gpu.write_image(
            upload.texture,
            upload.layout,
            upload.format,
            data,
            key.1,
            bytes,
        ) {
            cached.written = end;
            return end == upload.bytes();
        }
        cached.upload = None;
        self.resident -= upload.bytes();
        gpu.free(upload.texture);
        false
    }

    fn load<G: Gpu<Texture = T>>(
        &mut self,
        gpu: &mut G,
        assets: &AssetStore,
        id: u64,
        tile: u32,
        whole: bool,
    ) -> Option<(T, Layout)> {
        let key = (id, tile);
        let (revision, now) = (assets.textures.revision(TextureId(id)), self.frames);
        if let Some(cached) = self.textures.get_mut(&key) {
            if cached.revision == revision {
                cached.used = now;
                let upload = cached.upload?;
                let ready = cached.written == upload.bytes()
                    || whole
                        && self.write(
                            gpu,
                            assets.textures.get(TextureId(id))?,
                            key,
                            upload.bytes(),
                        );
                return ready.then_some((upload.texture, upload.layout));
            }
            if cached.upload.is_none() && cached.revision == 0 && cached.used == now {
                return None;
            }
        }
        let data = assets.textures.get(TextureId(id)).filter(|data| {
            data.array_layers.is_none()
                && data.width > 0
                && data.height > 0
                && (data.is_compressed() || rgba8(data))
        })?;
        let old = self.textures.remove(&key);
        let failed_before = old.as_ref().is_some_and(|old| old.upload.is_none());
        let mut old = old.and_then(|old| old.upload);
        let filtering = Filtering {
            magnify: data.sampler.mag == Filter::Linear,
            minify: true,
        };
        let wanted = gpu
            .image(data)
            .map(|(layout, format)| (layout, format, filtering));
        if let Some(upload) =
            old.take_if(|old| wanted != Some((old.layout, old.format, old.filtering)))
        {
            self.resident -= upload.bytes();
            gpu.free(upload.texture);
        }
        let Some((layout, format, filtering)) = wanted else {
            log::warn!(
                "texture {id} ({}x{}): this GPU cannot draw its format",
                data.width,
                data.height
            );
            self.textures.insert(
                key,
                Cached {
                    upload: None,
                    written: 0,
                    revision,
                    used: now,
                },
            );
            return None;
        };
        let texture = match old {
            Some(old) => old.texture,
            None => match self.create(gpu, assets, layout, format, filtering) {
                Some(texture) => texture,
                None => {
                    if !failed_before {
                        log::warn!(
                            "texture {id} ({}x{}): out of GPU memory, not drawn until it fits",
                            data.width,
                            data.height
                        );
                    }
                    self.textures.insert(
                        key,
                        Cached {
                            upload: None,
                            written: 0,
                            revision: 0,
                            used: now,
                        },
                    );
                    return None;
                }
            },
        };
        let upload = Upload {
            texture,
            layout,
            format,
            filtering,
        };
        self.textures.insert(
            key,
            Cached {
                upload: Some(upload),
                written: 0,
                revision,
                used: now,
            },
        );
        if !whole {
            self.unfinished.retain(|&waiting| waiting != key);
            self.unfinished.push_back(key);
            return None;
        }
        self.write(gpu, data, key, upload.bytes())
            .then_some((texture, layout))
    }

    fn create<G: Gpu<Texture = T>>(
        &mut self,
        gpu: &mut G,
        assets: &AssetStore,
        layout: Layout,
        format: Format,
        filtering: Filtering,
    ) -> Option<T> {
        let bytes = layout.texels() * format.texel_bytes();
        while (self.resident + bytes > self.budget || !gpu.room(bytes)) && self.evict_oldest(gpu) {}
        let texture = gpu.create(layout, format, filtering).or_else(|| {
            self.free_unused(gpu, assets);
            loop {
                if let Some(texture) = gpu.create(layout, format, filtering) {
                    break Some(texture);
                }
                if !self.evict_oldest(gpu) {
                    break None;
                }
            }
        })?;
        self.resident += bytes;
        self.peak = self.peak.max(self.resident);
        Some(texture)
    }

    fn evict_oldest<G: Gpu<Texture = T>>(&mut self, gpu: &mut G) -> bool {
        let now = self.frames;
        let oldest = self
            .textures
            .iter()
            .filter(|(_, c)| c.upload.is_some() && c.used < now)
            .min_by_key(|(_, c)| c.used)
            .map(|(&key, _)| key);
        let Some(upload) = oldest
            .and_then(|key| self.textures.remove(&key))
            .and_then(|c| c.upload)
        else {
            return false;
        };
        self.resident -= upload.bytes();
        gpu.free(upload.texture);
        true
    }

    fn mask<G: Gpu<Texture = T>>(&mut self, gpu: &mut G, mask: &Mask) -> Option<(T, Layout)> {
        if let Some(cached) = self.masks.get_mut(mask) {
            cached.used = self.frames;
            return Some((cached.texture, cached.layout));
        }
        let layout = Layout::for_image(u32::from(mask.size.0), u32::from(mask.size.1), G::SIDES);
        let texture = gpu
            .create(layout, Format::A8, Filtering::LINEAR)
            .or_else(|| {
                self.evict_masks(gpu, 0);
                gpu.create(layout, Format::A8, Filtering::LINEAR)
            })?;
        gpu.write_mask(texture, layout, mask);
        self.masks.insert(
            *mask,
            CachedMask {
                texture,
                layout,
                used: self.frames,
            },
        );
        Some((texture, layout))
    }

    pub fn upload_glyphs<G: Gpu<Texture = T>>(&mut self, gpu: &mut G, atlas: &mut GlyphAtlas) {
        for region in atlas.take_dirty() {
            if let Some(&Some((texture, layout))) = self.glyph_pages.get(region.page as usize) {
                let page = &atlas.pages()[region.page as usize];
                gpu.write_glyphs(
                    texture,
                    layout,
                    page.pixels(),
                    page.size(),
                    [region.x, region.y, region.width, region.height],
                );
            }
        }
        let pages = atlas.pages();
        if self.glyph_pages.len() < pages.len() {
            self.glyph_pages.resize(pages.len(), None);
        }
        for (index, page) in pages.iter().enumerate() {
            if self.glyph_pages[index].is_some() {
                continue;
            }
            let layout = Layout::for_image(page.size(), page.size(), G::SIDES);
            let texture = gpu
                .create(layout, Format::A8, Filtering::LINEAR)
                .or_else(|| {
                    self.evict_masks(gpu, 0);
                    gpu.create(layout, Format::A8, Filtering::LINEAR)
                });
            let Some(texture) = texture else {
                if !std::mem::replace(&mut self.warned_glyphs, true) {
                    log::warn!(
                        "glyph atlas page {index}: out of GPU memory, its text is not drawn until it fits"
                    );
                }
                continue;
            };
            gpu.write_glyphs(
                texture,
                layout,
                page.pixels(),
                page.size(),
                [0, 0, page.size(), page.size()],
            );
            self.glyph_pages[index] = Some((texture, layout));
        }
    }

    pub fn free_unused<G: Gpu<Texture = T>>(&mut self, gpu: &mut G, assets: &AssetStore) {
        self.evict(gpu, assets);
        self.evict_masks(gpu, 0);
    }

    fn evict<G: Gpu<Texture = T>>(&mut self, gpu: &mut G, assets: &AssetStore) {
        let resident = &mut self.resident;
        self.textures.retain(|&(id, _), cached| {
            let alive = assets.textures.contains(TextureId(id));
            if !alive && let Some(upload) = cached.upload {
                *resident -= upload.bytes();
                gpu.free(upload.texture);
            }
            alive
        });
        self.evict_masks(gpu, EVICT_EVERY_FRAMES);
    }

    fn evict_masks<G: Gpu<Texture = T>>(&mut self, gpu: &mut G, frames: u64) {
        let now = self.frames;
        self.masks.retain(|_, cached| {
            let keep = now - cached.used < frames.max(1);
            if !keep {
                gpu.free(cached.texture);
            }
            keep
        });
    }
}

#[cfg(test)]
mod tests {
    use ember_quad2d::mask::Plane;

    use super::*;

    #[derive(Default)]
    struct Fake {
        capacity: usize,
        next: u32,
        live: Vec<u32>,
        creates: usize,
        filterings: Vec<Filtering>,
        writes: Vec<u32>,
        tiles_written: Vec<u32>,
        slices: Vec<(u32, Range<usize>)>,
        unreadable: bool,
    }

    impl Gpu for Fake {
        type Texture = u32;
        const SIDES: RangeInclusive<u32> = 8..=64;

        fn create(&mut self, _: Layout, _: Format, filtering: Filtering) -> Option<u32> {
            self.creates += 1;
            self.filterings.push(filtering);
            if self.live.len() >= self.capacity {
                return None;
            }
            self.next += 1;
            self.live.push(self.next);
            Some(self.next)
        }

        fn free(&mut self, texture: u32) {
            assert!(self.live.contains(&texture), "{texture} freed twice");
            self.live.retain(|&t| t != texture);
        }

        fn tiles(&self, data: &TextureData) -> Option<Tiles> {
            (data.width > 64).then_some(Tiles {
                width: data.width,
                height: data.height,
                tile_width: 64,
                tile_height: 64,
            })
        }

        fn slice(&self, _: &TextureData, _: Layout, _: Format) -> usize {
            100
        }

        fn write_image(
            &mut self,
            texture: u32,
            layout: Layout,
            format: Format,
            _: &TextureData,
            tile: u32,
            bytes: Range<usize>,
        ) -> bool {
            self.slices.push((texture, bytes.clone()));
            if bytes.end == layout.texels() * format.texel_bytes() {
                self.writes.push(texture);
                self.tiles_written.push(tile);
            }
            !self.unreadable
        }

        fn write_mask(&mut self, texture: u32, _: Layout, _: &Mask) {
            self.writes.push(texture);
        }

        fn write_glyphs(&mut self, texture: u32, _: Layout, _: &[u8], _: u32, _: [u32; 4]) {
            self.writes.push(texture);
        }
    }

    fn gpu(capacity: usize) -> Fake {
        Fake {
            capacity,
            ..Default::default()
        }
    }

    fn image(assets: &mut AssetStore, side: u32) -> Source {
        Source::Texture(
            assets
                .textures
                .insert(TextureData {
                    width: side,
                    height: side,
                    pixels: vec![255; (side * side * 4) as usize],
                    ..Default::default()
                })
                .0,
        )
    }

    fn mask(side: u16) -> Mask {
        Mask {
            size: (side, side),
            rect: [0.0, 0.0, f32::from(side), f32::from(side)],
            radii: [2.0; 4],
            widths: [0.0; 4],
            plane: Plane::Fill,
        }
    }

    fn id(source: Source) -> TextureId {
        let Source::Texture(id) = source else {
            unreachable!()
        };
        TextureId(id)
    }

    fn next_eviction(cache: &mut TextureCache<u32>, gpu: &mut Fake, assets: &AssetStore) {
        loop {
            cache.end_frame();
            if cache.frames.is_multiple_of(EVICT_EVERY_FRAMES) {
                break;
            }
            cache.begin_frame(gpu, assets);
        }
        cache.begin_frame(gpu, assets);
    }

    #[test]
    fn a_texture_is_written_again_when_its_revision_changes_and_freed_when_its_asset_goes() {
        let (mut gpu, mut assets, mut cache) = (gpu(8), AssetStore::new(), TextureCache::default());
        let source = image(&mut assets, 4);
        cache.begin_frame(&mut gpu, &assets);
        assert_eq!(cache.get(&mut gpu, &assets, &[], Source::White), None);
        let (texture, layout) = cache.get(&mut gpu, &assets, &[], source).unwrap();
        assert_eq!(
            (texture, layout),
            (
                1,
                Layout {
                    width: 8,
                    height: 8,
                    image_width: 4,
                    image_height: 4
                }
            )
        );
        cache.get(&mut gpu, &assets, &[], source);
        assert_eq!(gpu.writes, [1], "written once while unchanged");
        assets.textures.get_mut(id(source)).unwrap();
        assert_eq!(
            cache.get(&mut gpu, &assets, &[], source).unwrap().0,
            1,
            "the same layout is rewritten in place"
        );
        assets.textures.get_mut(id(source)).unwrap().sampler.mag = Filter::Nearest;
        assert_eq!(
            cache.get(&mut gpu, &assets, &[], source).unwrap().0,
            2,
            "another filter is another texture"
        );
        let nearest = Filtering {
            magnify: false,
            minify: true,
        };
        assert_eq!(
            gpu.filterings,
            [Filtering::LINEAR, nearest],
            "a nearest image still minifies linearly"
        );
        assets.textures.get_mut(id(source)).unwrap().width = 2;
        assert_eq!(
            cache.get(&mut gpu, &assets, &[], source),
            None,
            "not drawable: 4x4 texels for 2x4"
        );
        assert_eq!((&gpu.writes[..], &gpu.live[..]), (&[1, 1, 2][..], &[2][..]));
        assets.textures.remove(id(source));
        cache.end_frame();
        cache.begin_frame(&mut gpu, &assets);
        assert_eq!(gpu.live, [2], "freed only on an eviction frame");
        next_eviction(&mut cache, &mut gpu, &assets);
        assert!(gpu.live.is_empty());
    }

    #[test]
    fn masks_are_shared_by_shape_and_freed_a_while_after_their_last_draw() {
        let (mut gpu, assets, mut cache) = (gpu(8), AssetStore::new(), TextureCache::default());
        let masks = [mask(10), mask(10), mask(12)];
        cache.begin_frame(&mut gpu, &assets);
        let [a, b, c] = [0, 1, 2].map(|i| {
            cache
                .get(&mut gpu, &assets, &masks, Source::Mask(i))
                .unwrap()
        });
        assert!(
            cache
                .get(&mut gpu, &assets, &masks, Source::Mask(masks.len() as u32))
                .is_none()
        );
        assert_eq!((a.0, b.0, c.0), (1, 1, 2));
        assert_eq!(
            a.1,
            Layout {
                width: 16,
                height: 16,
                image_width: 10,
                image_height: 10
            }
        );
        cache.end_frame();
        cache.begin_frame(&mut gpu, &assets);
        cache.get(&mut gpu, &assets, &masks, Source::Mask(2));
        next_eviction(&mut cache, &mut gpu, &assets);
        assert_eq!(
            (gpu.writes, gpu.live),
            (vec![1, 2], vec![2]),
            "the mask last drawn on frame 0 is gone on frame 60"
        );
    }

    #[test]
    fn running_out_of_memory_frees_past_masks_and_retries_once_a_frame() {
        let (mut gpu, mut assets, mut cache) = (gpu(1), AssetStore::new(), TextureCache::default());
        let masks = [mask(10)];
        let [first, second] = [image(&mut assets, 4), image(&mut assets, 4)];
        cache.begin_frame(&mut gpu, &assets);
        assert_eq!(
            cache
                .get(&mut gpu, &assets, &masks, Source::Mask(0))
                .unwrap()
                .0,
            1
        );
        assert_eq!(
            cache.get(&mut gpu, &assets, &masks, first),
            None,
            "the mask was drawn this frame"
        );
        cache.end_frame();
        cache.begin_frame(&mut gpu, &assets);
        assert_eq!(
            cache.get(&mut gpu, &assets, &masks, first).unwrap().0,
            2,
            "last frame's mask made room"
        );
        let creates = gpu.creates;
        for _ in 0..3 {
            assert_eq!(cache.get(&mut gpu, &assets, &masks, second), None);
        }
        assert_eq!(
            gpu.creates - creates,
            2,
            "the first lookup tries, and again after evicting"
        );
        cache.end_frame();
        cache.begin_frame(&mut gpu, &assets);
        assert!(cache.get(&mut gpu, &assets, &masks, first).is_some());
        assert_eq!(cache.get(&mut gpu, &assets, &masks, second), None);
        assert_eq!(cache.get(&mut gpu, &assets, &masks, second), None);
        assert_eq!(gpu.creates - creates, 4, "and once more the next frame");
        assets.textures.remove(id(first));
        next_eviction(&mut cache, &mut gpu, &assets);
        assert_eq!(cache.get(&mut gpu, &assets, &masks, second).unwrap().0, 3);
    }

    #[test]
    fn past_the_budget_the_texture_drawn_longest_ago_goes_first_and_uploads_again_when_drawn() {
        let (mut gpu, mut assets, mut cache) = (gpu(8), AssetStore::new(), TextureCache::default());
        cache.set_budget(2 * 8 * 8 * 4);
        let [a, b, c] = [
            image(&mut assets, 4),
            image(&mut assets, 4),
            image(&mut assets, 4),
        ];
        let frame = |cache: &mut TextureCache<u32>, gpu: &mut Fake, sources: &[Source]| {
            cache.begin_frame(gpu, &assets);
            let drawn: Vec<u32> = sources
                .iter()
                .map(|&s| cache.get(gpu, &assets, &[], s).unwrap().0)
                .collect();
            cache.end_frame();
            drawn
        };
        assert_eq!(frame(&mut cache, &mut gpu, &[a, b]), [1, 2]);
        assert_eq!(
            frame(&mut cache, &mut gpu, &[b, c]),
            [2, 3],
            "a, idle for a frame, made room"
        );
        assert_eq!(gpu.live, [2, 3]);
        assert_eq!(
            frame(&mut cache, &mut gpu, &[c, a]),
            [3, 4],
            "b went, not c, which this frame drew"
        );
        assert_eq!(
            (&gpu.live[..], &gpu.writes[..]),
            (&[3, 4][..], &[1, 2, 3, 4][..])
        );
        assert_eq!(
            frame(&mut cache, &mut gpu, &[a, b, c]).len(),
            3,
            "a frame that needs more than the budget goes over"
        );
    }

    #[test]
    fn the_peak_is_the_most_held_since_it_was_last_taken() {
        let (mut gpu, mut assets, mut cache) = (gpu(8), AssetStore::new(), TextureCache::default());
        let (a, b) = (image(&mut assets, 4), image(&mut assets, 4));
        cache.begin_frame(&mut gpu, &assets);
        cache.get(&mut gpu, &assets, &[], a);
        cache.get(&mut gpu, &assets, &[], b);
        cache.end_frame();
        let Source::Texture(id) = b else {
            unreachable!()
        };
        assets.textures.remove(TextureId(id));
        next_eviction(&mut cache, &mut gpu, &assets);
        let (one, _) = cache.resident();
        assert_eq!(cache.take_peak(), 2 * one);
        assert_eq!(
            cache.take_peak(),
            one,
            "taking it starts again from what is held"
        );
    }

    #[test]
    fn tiles_upload_on_their_own_draws_and_the_idle_ones_go_first() {
        let (mut gpu, mut assets, mut cache) = (gpu(8), AssetStore::new(), TextureCache::default());
        let sheet = image(&mut assets, 200);
        let other = image(&mut assets, 4);
        cache.set_budget(3 * 64 * 64 * 4);
        let tiles = cache.tiles(&gpu, &assets, sheet).unwrap();
        assert_eq!((tiles.columns(), tiles.rows()), (4, 4));
        assert_eq!(cache.tiles(&gpu, &assets, other), None);
        assert_eq!(cache.tiles(&gpu, &assets, Source::White), None);
        let Source::Texture(id) = sheet else {
            unreachable!()
        };
        cache.begin_frame(&mut gpu, &assets);
        assert_eq!(
            [0, 5, 0].map(|tile| cache.tile(&mut gpu, &assets, id, tile).unwrap().0),
            [1, 2, 1]
        );
        cache.end_frame();
        cache.begin_frame(&mut gpu, &assets);
        cache.tile(&mut gpu, &assets, id, 5);
        cache.tile(&mut gpu, &assets, id, 15);
        assert!(
            cache.tile(&mut gpu, &assets, id, 9).is_some(),
            "over the budget, tile 0 drawn a frame ago makes room"
        );
        assert_eq!(
            (&gpu.tiles_written[..], &gpu.live[..]),
            (&[0, 5, 15, 9][..], &[2, 3, 4][..])
        );
        assert_eq!(
            gpu.filterings,
            [Filtering::LINEAR; 4],
            "the tiles of a linear sheet filter like the whole sheet"
        );
        assets.textures.remove(TextureId(id));
        next_eviction(&mut cache, &mut gpu, &assets);
        assert!(gpu.live.is_empty(), "every tile goes with its image");
    }

    #[test]
    fn texels_that_cannot_be_had_free_the_texture_until_the_image_changes() {
        let (mut gpu, mut assets, mut cache) = (
            Fake {
                capacity: 8,
                unreadable: true,
                ..Default::default()
            },
            AssetStore::new(),
            TextureCache::default(),
        );
        let source = image(&mut assets, 4);
        cache.begin_frame(&mut gpu, &assets);
        assert_eq!(cache.get(&mut gpu, &assets, &[], source), None);
        assert_eq!(cache.get(&mut gpu, &assets, &[], source), None);
        assert_eq!((gpu.creates, gpu.live.len()), (1, 0), "tried once");
        gpu.unreadable = false;
        assets.textures.get_mut(id(source)).unwrap();
        assert!(cache.get(&mut gpu, &assets, &[], source).is_some());
    }

    #[test]
    fn a_warmed_texture_comes_in_slices_and_is_drawn_only_once_it_is_whole() {
        let (mut gpu, mut assets, mut cache) = (gpu(8), AssetStore::new(), TextureCache::default());
        let [a, b] = [image(&mut assets, 4), image(&mut assets, 4)].map(|source| id(source).0);
        cache.begin_frame(&mut gpu, &assets);
        assert_eq!(
            [a, b].map(|id| cache.warm(&mut gpu, &assets, id, 0)),
            [None, None]
        );
        assert!(
            gpu.slices.is_empty(),
            "a warmed texture is only made room for"
        );
        cache.advance(&mut gpu, &assets, || false);
        assert_eq!(
            gpu.slices,
            [(1, 0..100)],
            "one slice even when no time is left"
        );
        cache.end_frame();
        cache.begin_frame(&mut gpu, &assets);
        assert_eq!(cache.warm(&mut gpu, &assets, a, 0), None);
        assert_eq!(
            cache.tile(&mut gpu, &assets, b, 0).map(|t| t.0),
            Some(2),
            "a draw in view writes the whole texture"
        );
        let mut slices = 0;
        cache.advance(&mut gpu, &assets, || {
            slices += 1;
            slices < 2
        });
        assert_eq!(
            gpu.slices[1..],
            [(2, 0..256), (1, 100..200), (1, 200..256)],
            "nobody has to submit it again"
        );
        assert_eq!(cache.warm(&mut gpu, &assets, a, 0).map(|t| t.0), Some(1));
        cache.advance(&mut gpu, &assets, || panic!("nothing left to write"));
        assert_eq!((gpu.writes, gpu.creates), (vec![2, 1], 2));
    }

    #[test]
    fn an_unfinished_texture_finishes_when_seen_and_starts_over_when_its_image_changes() {
        let (mut gpu, mut assets, mut cache) = (gpu(8), AssetStore::new(), TextureCache::default());
        let [seen, changed, gone] = [
            image(&mut assets, 4),
            image(&mut assets, 4),
            image(&mut assets, 4),
        ]
        .map(|source| id(source).0);
        cache.begin_frame(&mut gpu, &assets);
        for id in [seen, changed, gone] {
            cache.warm(&mut gpu, &assets, id, 0);
        }
        cache.advance(&mut gpu, &assets, || false);
        assert_eq!(cache.tile(&mut gpu, &assets, seen, 0).map(|t| t.0), Some(1));
        assert_eq!(gpu.slices, [(1, 0..100), (1, 100..256)], "the rest at once");
        cache.advance(&mut gpu, &assets, || false);
        assets.textures.get_mut(TextureId(changed)).unwrap();
        assets.textures.remove(TextureId(gone));
        cache.advance(&mut gpu, &assets, || true);
        assert_eq!(gpu.slices[2..], [(2, 0..100)], "neither goes on by itself");
        assert_eq!(cache.warm(&mut gpu, &assets, changed, 0), None);
        cache.advance(&mut gpu, &assets, || true);
        assert_eq!(gpu.slices[3..], [(2, 0..100), (2, 100..200), (2, 200..256)]);
        assert_eq!(
            cache.warm(&mut gpu, &assets, changed, 0).map(|t| t.0),
            Some(2)
        );
        next_eviction(&mut cache, &mut gpu, &assets);
        assert_eq!(gpu.live, [1, 2]);
    }

    #[test]
    fn a_texture_that_changes_every_frame_waits_once_and_lets_the_others_finish() {
        let (mut gpu, mut assets, mut cache) = (gpu(8), AssetStore::new(), TextureCache::default());
        let [changing, still] =
            [image(&mut assets, 4), image(&mut assets, 4)].map(|source| id(source).0);
        cache.begin_frame(&mut gpu, &assets);
        for _ in 0..8 {
            assets.textures.get_mut(TextureId(changing)).unwrap();
            for id in [changing, still] {
                cache.warm(&mut gpu, &assets, id, 0);
            }
            cache.advance(&mut gpu, &assets, || false);
        }
        assert!(cache.warm(&mut gpu, &assets, still, 0).is_some());
        assert_eq!(cache.unfinished.len(), 1);
    }

    #[test]
    fn an_unfinished_texture_can_be_evicted_or_fail_and_leaves_the_queue() {
        let (mut gpu, mut assets, mut cache) = (gpu(8), AssetStore::new(), TextureCache::default());
        cache.set_budget(2 * 8 * 8 * 4);
        let [warmed, b, c] = [
            image(&mut assets, 4),
            image(&mut assets, 4),
            image(&mut assets, 4),
        ]
        .map(|source| id(source).0);
        cache.begin_frame(&mut gpu, &assets);
        cache.warm(&mut gpu, &assets, warmed, 0);
        cache.advance(&mut gpu, &assets, || false);
        cache.end_frame();
        cache.begin_frame(&mut gpu, &assets);
        assert!(
            [b, c]
                .iter()
                .all(|&id| cache.tile(&mut gpu, &assets, id, 0).is_some())
        );
        assert_eq!(gpu.live, [2, 3], "the draws in view took its place");
        cache.advance(&mut gpu, &assets, || panic!("nothing left to write"));
        cache.end_frame();
        cache.begin_frame(&mut gpu, &assets);
        cache.warm(&mut gpu, &assets, warmed, 0);
        gpu.unreadable = true;
        cache.advance(&mut gpu, &assets, || true);
        assert_eq!(
            (
                cache.warm(&mut gpu, &assets, warmed, 0),
                gpu.live.len(),
                cache.resident
            ),
            (None, 1, 256)
        );
    }
}
