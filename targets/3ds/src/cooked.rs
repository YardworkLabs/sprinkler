#[cfg(feature = "animation-lz4")]
mod animation;

#[cfg(feature = "seek-lz4")]
const OPEN_SHEETS: usize = 8;

#[derive(Default)]
pub struct Stream {
    #[cfg(feature = "animation-lz4")]
    block: animation::Block,
    #[cfg(feature = "seek-lz4")]
    sheets: Vec<(PathBuf, Asset)>,
}

use std::fs::File;
use std::io;
#[cfg(not(feature = "seek-lz4"))]
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
#[cfg(feature = "seek-lz4")]
use std::path::PathBuf;
use std::sync::Arc;

use ember_3ds_texture::{Header, MAGIC};
use ember_asset::{
    Error, PixelFormat, Result, TextureDimension, TextureFormat, TextureImage,
    TextureImportSettings, register_texture_format,
};
use ember_core::ember_gfx::{CompressedPayload, TextureData};
#[cfg(feature = "seek-lz4")]
use ember_pack::blocks::Asset;
use ember_quad2d::texture::{Layout, Tiles};

struct Cooked;

impl TextureFormat for Cooked {
    fn name(&self) -> &str {
        "3DS texture"
    }

    fn extensions(&self) -> &[&str] {
        &[]
    }

    fn sniff(&self, head: &[u8]) -> bool {
        head.starts_with(&MAGIC)
    }

    fn decode(&self, bytes: &[u8], settings: &TextureImportSettings) -> Result<TextureImage> {
        let header = Header::parse(bytes)
            .ok_or_else(|| Error::Invalid("not a 3DS texture header this build reads".into()))?;
        Ok(TextureImage {
            name: settings.name.clone(),
            dimension: TextureDimension::D2,
            width: header.width,
            height: header.height,
            depth: 1,
            format: PixelFormat::Native {
                srgb: settings.srgb,
            },
            levels: vec![bytes.to_vec()],
            generate_mips: false,
            sampler: settings.sampler,
            svg: None,
        })
    }

    fn cacheable(&self) -> bool {
        false
    }
}

pub fn register() {
    register_texture_format(Arc::new(Cooked), false)
        .expect("a format without extensions takes none from another");
}

pub fn header(data: &TextureData) -> Option<Header<'_>> {
    match data.compressed.as_deref()? {
        CompressedPayload::Native(bytes) => Header::parse(bytes),
        CompressedPayload::Basis(_) | CompressedPayload::Blocks { .. } => None,
    }
}

pub fn tiles(header: &Header) -> Option<Tiles> {
    (header.tiles() != (1, 1)).then(|| Tiles {
        width: header.image_width.into(),
        height: header.image_height.into(),
        tile_width: header.texture_width.into(),
        tile_height: header.texture_height.into(),
    })
}

pub fn layout(header: &Header) -> Layout {
    tiles(header).map_or(
        Layout {
            width: header.texture_width.into(),
            height: header.texture_height.into(),
            image_width: header.image_width.into(),
            image_height: header.image_height.into(),
        },
        |tiles| tiles.layout(),
    )
}

pub fn read_texels(root: &Path, header: &Header, tile: u32, out: &mut [u8]) -> io::Result<()> {
    if out.len() != header.tile_bytes() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Stream::default().read(root, header, tile, 0, out)
}

impl Stream {
    pub fn read(
        &mut self,
        root: &Path,
        header: &Header,
        tile: u32,
        from: usize,
        out: &mut [u8],
    ) -> io::Result<()> {
        let path = root.join(header.texels);
        #[cfg(feature = "animation-lz4")]
        if header.texels.ends_with(".pica.lz4") {
            return animation::read(&mut self.block, &mut File::open(path)?, header, tile, out);
        }
        #[cfg(feature = "seek-lz4")]
        {
            let asset = self.sheet(path)?;
            let offset = u64::from(tile) * header.tile_bytes() as u64 + from as u64;
            if asset.len() != header.texel_bytes() as u64
                || from + out.len() > header.tile_bytes()
                || asset.read_at(offset, out)? != out.len()
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(())
        }
        #[cfg(not(feature = "seek-lz4"))]
        {
            let mut file = File::open(path)?;
            let len = file.metadata()?.len();
            if len != header.texel_bytes() as u64 || from + out.len() > header.tile_bytes() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "{len} bytes of texels, the header asks for {}",
                        header.texel_bytes()
                    ),
                ));
            }
            let offset = u64::from(tile) * header.tile_bytes() as u64 + from as u64;
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(out)
        }
    }

    #[cfg(feature = "seek-lz4")]
    fn sheet(&mut self, path: PathBuf) -> io::Result<&mut Asset> {
        if let Some((_, front)) = self.sheets.first_mut().filter(|(open, _)| *open != path) {
            front.release_buffers();
        }
        if let Some(at) = self.sheets.iter().position(|(open, _)| *open == path) {
            self.sheets[..=at].rotate_right(1);
        } else {
            let file = File::open(&path)?;
            #[cfg(feature = "indexed-textures")]
            let asset = ember_3ds_texture::indexed::open(file)?;
            #[cfg(not(feature = "indexed-textures"))]
            let asset = Asset::with_decoder(file, ember_pack::blocks::MAGIC, crate::lz4::decode)?;
            self.sheets.truncate(OPEN_SHEETS - 1);
            self.sheets.insert(0, (path, asset));
        }
        Ok(&mut self.sheets[0].1)
    }
}

#[cfg(test)]
mod tests {
    use ember_3ds_texture::Format;
    use ember_core::ember_gfx::Filter;

    use super::*;

    #[test]
    fn a_cooked_image_loads_at_its_source_size_and_reads_its_texels_from_beside_it() {
        register();
        let header = Header {
            format: Format::Rgb565,
            width: 4096,
            height: 3797,
            image_width: 8,
            image_height: 8,
            texture_width: 8,
            texture_height: 8,
            texels: "a.png.pica",
        };
        let settings = TextureImportSettings {
            name: "a".into(),
            sampler: ember_core::ember_gfx::Sampler {
                mag: Filter::Nearest,
                ..Default::default()
            },
            ..Default::default()
        };
        let data = ember_asset::decode_image_with(&header.to_bytes().unwrap(), &settings).unwrap();
        assert_eq!(
            (data.width, data.height, data.pixels.len(), data.sampler.mag),
            (4096, 3797, 0, Filter::Nearest)
        );
        assert_eq!(super::header(&data), Some(header.clone()));
        assert!(ember_quad2d::texture::drawable(&data));
        assert_eq!(
            (layout(&header), tiles(&header)),
            (
                Layout {
                    width: 8,
                    height: 8,
                    image_width: 8,
                    image_height: 8
                },
                None
            )
        );
        let dir = std::env::temp_dir().join(format!("ember-3ds-cooked-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let texels: Vec<u8> = (0..128).collect();
        std::fs::write(dir.join("a.png.pica"), &texels).unwrap();
        let mut out = vec![0; header.texel_bytes()];
        read_texels(&dir, &header, 0, &mut out).unwrap();
        assert_eq!(out, texels);
        assert_eq!(
            read_texels(&dir, &header, 0, &mut [0; 64])
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        let sheet = Header {
            image_width: 20,
            image_height: 8,
            texels: "b.png.pica",
            ..header
        };
        assert_eq!(
            tiles(&sheet),
            Some(Tiles {
                width: 20,
                height: 8,
                tile_width: 8,
                tile_height: 8
            })
        );
        assert_eq!(
            layout(&sheet),
            Layout {
                width: 8,
                height: 8,
                image_width: 8,
                image_height: 8
            }
        );
        let texels: Vec<u8> = (0..=255).chain(0..128).map(|b| b as u8).collect();
        std::fs::write(dir.join("b.png.pica"), &texels).unwrap();
        let mut tile = vec![0; sheet.tile_bytes()];
        read_texels(&dir, &sheet, 2, &mut tile).unwrap();
        assert_eq!(tile, texels[256..], "the third of three tiles");
        #[cfg(feature = "seek-lz4")]
        {
            let mut stream = Stream::default();
            for (tile, want) in [(2, 256), (0, 0), (1, 128)] {
                let mut out = vec![0; sheet.tile_bytes()];
                stream.read(&dir, &sheet, tile, 0, &mut out).unwrap();
                assert_eq!(out, texels[want..want + 128]);
                stream.read(&dir, &sheet, tile, 96, &mut out[..32]).unwrap();
                assert_eq!(out[..32], texels[want + 96..want + 128], "the last band");
                assert!(
                    stream.read(&dir, &sheet, tile, 96, &mut out[..64]).is_err(),
                    "past the tile"
                );
            }
            assert_eq!(stream.sheets.len(), 1, "opened once for its three tiles");
            let names: Vec<_> = (0..=OPEN_SHEETS).map(|i| format!("{i}.png.pica")).collect();
            for (i, name) in names.iter().enumerate() {
                std::fs::write(dir.join(name), [i as u8; 384]).unwrap();
                let header = Header {
                    texels: name,
                    ..sheet
                };
                stream.read(&dir, &header, 1, 0, &mut tile).unwrap();
                assert_eq!(tile, [i as u8; 128]);
            }
            let kept: Vec<_> = stream.sheets.iter().map(|(path, _)| path.clone()).collect();
            let latest: Vec<_> = names[1..].iter().rev().map(|n| dir.join(n)).collect();
            assert_eq!(kept, latest);
            let gone = Header {
                texels: "gone.png.pica",
                ..sheet
            };
            assert!(stream.read(&dir, &gone, 0, 0, &mut tile).is_err());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
