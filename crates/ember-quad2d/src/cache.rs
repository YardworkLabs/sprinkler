use std::collections::HashMap;
use std::ops::RangeInclusive;

use ember_core::AssetStore;
use ember_core::ember_gfx::{Filter, TextureData, TextureId};
use ember_ui::GlyphAtlas;

use crate::draw::Source;
use crate::mask::Mask;
use crate::texture::{Layout, drawable};

pub const EVICT_EVERY_FRAMES: u64 = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Rgba8,
    A8,
}

pub trait Gpu {
    type Texture: Copy;
    const SIDES: RangeInclusive<u32>;

    fn create(&mut self, layout: Layout, format: Format, linear: bool) -> Option<Self::Texture>;
    fn free(&mut self, texture: Self::Texture);
    fn write_image(&mut self, texture: Self::Texture, layout: Layout, data: &TextureData);
    fn write_mask(&mut self, texture: Self::Texture, layout: Layout, mask: &Mask);
    fn write_glyphs(
        &mut self,
        texture: Self::Texture,
        layout: Layout,
        pixels: &[u8],
        size: u32,
        region: [u32; 4],
    );
}

struct Cached<T> {
    texture: Option<T>,
    layout: Layout,
    revision: u64,
    linear: bool,
}

struct CachedMask<T> {
    texture: T,
    layout: Layout,
    used: u64,
}

pub struct TextureCache<T> {
    textures: HashMap<u64, Cached<T>>,
    glyph_pages: Vec<Option<(T, Layout)>>,
    masks: HashMap<Mask, CachedMask<T>>,
    frames: u64,
    warned_glyphs: bool,
}

impl<T> Default for TextureCache<T> {
    fn default() -> Self {
        Self {
            textures: HashMap::new(),
            glyph_pages: Vec::new(),
            masks: HashMap::new(),
            frames: 0,
            warned_glyphs: false,
        }
    }
}

impl<T: Copy> TextureCache<T> {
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
        let id = match source {
            Source::White => return None,
            Source::Texture(id) => id,
            Source::Glyphs(page) => return self.glyph_pages.get(page as usize).copied().flatten(),
            Source::Mask(index) => {
                return masks
                    .get(index as usize)
                    .and_then(|mask| self.mask(gpu, mask));
            }
        };
        let revision = assets.textures.revision(TextureId(id));
        if let Some(cached) = self.textures.get(&id)
            && cached.revision == revision
        {
            return cached.texture.map(|texture| (texture, cached.layout));
        }
        let data = assets
            .textures
            .get(TextureId(id))
            .filter(|data| !data.is_compressed() && drawable(data))?;
        let layout = Layout::for_image(data.width, data.height, G::SIDES);
        let linear = data.sampler.mag == Filter::Linear;
        let old = self.textures.remove(&id);
        let failed_before = old.as_ref().is_some_and(|old| old.texture.is_none());
        let texture = match old {
            Some(Cached {
                texture: Some(texture),
                layout: old_layout,
                linear: old_linear,
                ..
            }) if old_layout == layout && old_linear == linear => Some(texture),
            old => {
                if let Some(texture) = old.and_then(|old| old.texture) {
                    gpu.free(texture);
                }
                gpu.create(layout, Format::Rgba8, linear).or_else(|| {
                    self.free_unused(gpu, assets);
                    gpu.create(layout, Format::Rgba8, linear)
                })
            }
        };
        let Some(texture) = texture else {
            if !failed_before {
                log::warn!(
                    "texture {id} ({}x{}): out of GPU memory, not drawn until it fits",
                    data.width,
                    data.height
                );
            }
            self.textures.insert(
                id,
                Cached {
                    texture: None,
                    layout,
                    revision: 0,
                    linear,
                },
            );
            return None;
        };
        gpu.write_image(texture, layout, data);
        self.textures.insert(
            id,
            Cached {
                texture: Some(texture),
                layout,
                revision,
                linear,
            },
        );
        Some((texture, layout))
    }

    fn mask<G: Gpu<Texture = T>>(&mut self, gpu: &mut G, mask: &Mask) -> Option<(T, Layout)> {
        if let Some(cached) = self.masks.get_mut(mask) {
            cached.used = self.frames;
            return Some((cached.texture, cached.layout));
        }
        let layout = Layout::for_image(u32::from(mask.size.0), u32::from(mask.size.1), G::SIDES);
        let texture = gpu.create(layout, Format::A8, true).or_else(|| {
            self.evict_masks(gpu, 0);
            gpu.create(layout, Format::A8, true)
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
            let texture = gpu.create(layout, Format::A8, true).or_else(|| {
                self.evict_masks(gpu, 0);
                gpu.create(layout, Format::A8, true)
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
        self.textures.retain(|&id, cached| {
            let alive = assets.textures.contains(TextureId(id));
            if !alive && let Some(texture) = cached.texture {
                gpu.free(texture);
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
    use crate::mask::Plane;

    use super::*;

    #[derive(Default)]
    struct Fake {
        capacity: usize,
        next: u32,
        live: Vec<u32>,
        creates: usize,
        writes: Vec<u32>,
    }

    impl Gpu for Fake {
        type Texture = u32;
        const SIDES: RangeInclusive<u32> = 8..=64;

        fn create(&mut self, _: Layout, _: Format, _: bool) -> Option<u32> {
            self.creates += 1;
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

        fn write_image(&mut self, texture: u32, _: Layout, _: &TextureData) {
            self.writes.push(texture);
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
    fn running_out_of_memory_frees_past_masks_and_retries_on_the_next_lookup() {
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
        assert_eq!(cache.get(&mut gpu, &assets, &masks, second), None);
        assert_eq!(cache.get(&mut gpu, &assets, &masks, second), None);
        assert_eq!(
            gpu.creates - creates,
            4,
            "each lookup tries, and again after evicting"
        );
        assets.textures.remove(id(first));
        next_eviction(&mut cache, &mut gpu, &assets);
        assert_eq!(cache.get(&mut gpu, &assets, &masks, second).unwrap().0, 3);
    }
}
