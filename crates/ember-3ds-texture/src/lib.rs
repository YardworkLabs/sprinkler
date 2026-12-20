pub mod indexed;

pub const MAGIC: [u8; 4] = *b"E3DT";
pub const TEXELS_SUFFIX: &str = ".pica";
pub const BLOCK_FILE_EXTENSIONS: &[&str] = &["bin", "dat"];

const VERSION: u16 = 1;
const HEADER_LEN: usize = 30;
const MORTON_X: [usize; 8] = [0, 1, 4, 5, 16, 17, 20, 21];
const MORTON_Y: [usize; 8] = [0, 2, 8, 10, 32, 34, 40, 42];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Rgba8 = 0,
    Rgba5551 = 2,
    Rgb565 = 3,
    Rgba4 = 4,
}

impl Format {
    pub fn from_gpu(n: u16) -> Option<Format> {
        [
            Format::Rgba8,
            Format::Rgba5551,
            Format::Rgb565,
            Format::Rgba4,
        ]
        .into_iter()
        .find(|&f| f as u16 == n)
    }

    pub fn texel_bytes(self) -> usize {
        if self == Format::Rgba8 { 4 } else { 2 }
    }

    pub fn put(self, out: &mut [u8], at: usize, [r, g, b, a]: [u8; 4]) {
        let q = |v: u8, levels: u16| (u16::from(v) * levels + 128) >> 8;
        let texel = match self {
            Format::Rgba8 => return out[at * 4..at * 4 + 4].copy_from_slice(&[a, b, g, r]),
            Format::Rgba5551 => {
                q(r, 31) << 11 | q(g, 31) << 6 | q(b, 31) << 1 | u16::from(a >= 128)
            }
            Format::Rgb565 => q(r, 31) << 11 | q(g, 63) << 5 | q(b, 31),
            Format::Rgba4 => q(r, 15) << 12 | q(g, 15) << 8 | q(b, 15) << 4 | q(a, 15),
        };
        out[at * 2..at * 2 + 2].copy_from_slice(&texel.to_le_bytes());
    }

    pub fn for_alpha(alpha: impl IntoIterator<Item = u8>) -> Format {
        let mut opaque = true;
        for a in alpha {
            if a != 255 && a != 0 {
                return Format::Rgba4;
            }
            opaque &= a == 255;
        }
        if opaque {
            Format::Rgb565
        } else {
            Format::Rgba5551
        }
    }
}

pub fn stays_under_its_root(path: &str) -> bool {
    !path.contains([':', '\\', '\0'])
        && path.split('/').all(|part| !part.is_empty() && part != "..")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header<'a> {
    pub format: Format,
    pub width: u32,
    pub height: u32,
    pub image_width: u16,
    pub image_height: u16,
    pub texture_width: u16,
    pub texture_height: u16,
    pub texels: &'a str,
}

impl<'a> Header<'a> {
    pub fn parse(bytes: &'a [u8]) -> Option<Header<'a>> {
        let u16_at = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
        let u32_at = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        if !bytes.starts_with(&MAGIC) || u16_at(4)? != VERSION {
            return None;
        }
        let path = bytes.get(HEADER_LEN..HEADER_LEN + usize::from(u16_at(28)?))?;
        let header = Header {
            format: Format::from_gpu(u16_at(6)?)?,
            width: u32_at(8)?,
            height: u32_at(12)?,
            image_width: u16_at(16)?,
            image_height: u16_at(18)?,
            texture_width: u16_at(20)?,
            texture_height: u16_at(22)?,
            texels: std::str::from_utf8(path).ok()?,
        };
        let side = |image: u16, texture: u16| {
            (8..=1024).contains(&texture) && texture.is_power_of_two() && image > 0
        };
        if !(side(header.image_width, header.texture_width)
            && side(header.image_height, header.texture_height))
        {
            return None;
        }
        let (columns, rows) = header.tiles();
        let bytes = u64::from(columns * rows) * header.tile_bytes() as u64;
        (header.width > 0
            && header.height > 0
            && u64::from(u32_at(24)?) == bytes
            && stays_under_its_root(header.texels))
        .then_some(header)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        let texel_bytes = u32::try_from(self.texel_bytes()).map_err(|_| {
            format!(
                "{}: {} bytes of texels, more than a header holds",
                self.texels,
                self.texel_bytes()
            )
        })?;
        let mut out = Vec::with_capacity(HEADER_LEN + self.texels.len());
        out.extend_from_slice(&MAGIC);
        for half in [VERSION, self.format as u16] {
            out.extend_from_slice(&half.to_le_bytes());
        }
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        for half in [
            self.image_width,
            self.image_height,
            self.texture_width,
            self.texture_height,
        ] {
            out.extend_from_slice(&half.to_le_bytes());
        }
        out.extend_from_slice(&texel_bytes.to_le_bytes());
        out.extend_from_slice(&(self.texels.len() as u16).to_le_bytes());
        out.extend_from_slice(self.texels.as_bytes());
        Ok(out)
    }

    pub fn tiles(&self) -> (u32, u32) {
        (
            u32::from(self.image_width).div_ceil(self.texture_width.into()),
            u32::from(self.image_height).div_ceil(self.texture_height.into()),
        )
    }

    pub fn tile_bytes(&self) -> usize {
        usize::from(self.texture_width)
            * usize::from(self.texture_height)
            * self.format.texel_bytes()
    }

    pub fn texel_bytes(&self) -> usize {
        let (columns, rows) = self.tiles();
        (columns * rows) as usize * self.tile_bytes()
    }
}

pub fn tiled_index(x: u32, y: u32, width: u32) -> usize {
    (y / 8) as usize * (width / 8) as usize * 64
        + (x / 8) as usize * 64
        + MORTON_X[x as usize & 7]
        + MORTON_Y[y as usize & 7]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> Header<'static> {
        Header {
            format: Format::Rgba4,
            width: 4096,
            height: 3797,
            image_width: 1024,
            image_height: 949,
            texture_width: 1024,
            texture_height: 1024,
            texels: "a/b.png.pica",
        }
    }

    #[test]
    fn a_header_rejects_texel_paths_that_leave_the_asset_root() {
        let base = header();
        assert!(Header::parse(&base.to_bytes().unwrap()).is_some());
        for texels in [
            "",
            "/abs/a.pica",
            "romfs:/a.pica",
            "a\\b.pica",
            "../a.pica",
            "a/../../b.pica",
            "a//b.pica",
            "a/",
        ] {
            let bytes = Header {
                texels,
                ..base.clone()
            }
            .to_bytes()
            .unwrap();
            assert_eq!(Header::parse(&bytes), None, "{texels:?}");
        }
    }

    #[test]
    fn a_header_reads_back_and_rejects_what_it_cannot_upload() {
        let bytes = header().to_bytes().unwrap();
        assert_eq!(Header::parse(&bytes), Some(header()));
        assert_eq!(header().texel_bytes(), 1024 * 1024 * 2);
        assert_eq!(Header::parse(&bytes[..bytes.len() - 1]), None, "a cut path");
        for (at, value) in [(0, 0u8), (4, 2), (6, 1), (21, 0), (17, 0), (26, 0x10)] {
            let mut bad = bytes.clone();
            bad[at] = value;
            assert_eq!(Header::parse(&bad), None, "byte {at} = {value}");
        }
        let too_wide = Header {
            image_width: 1025,
            texture_width: 2048,
            ..header()
        };
        assert_eq!(Header::parse(&too_wide.to_bytes().unwrap()), None);
        let huge = Header {
            format: Format::Rgba8,
            image_width: 65535,
            image_height: 65535,
            texture_width: 1024,
            texture_height: 1024,
            ..header()
        };
        assert!(
            huge.to_bytes()
                .unwrap_err()
                .contains("more than a header holds"),
            "64 by 64 tiles of 4 MiB"
        );
    }

    #[test]
    fn an_image_larger_than_its_texture_is_a_grid_of_tiles() {
        let tiled = Header {
            format: Format::Rgba5551,
            image_width: 4096,
            image_height: 3797,
            texture_width: 128,
            texture_height: 128,
            ..header()
        };
        assert_eq!(header().tiles(), (1, 1));
        assert_eq!(
            tiled.tiles(),
            (32, 30),
            "the last row holds 85 of its 128 rows"
        );
        assert_eq!(
            (tiled.tile_bytes(), tiled.texel_bytes()),
            (128 * 128 * 2, 32 * 30 * 128 * 128 * 2)
        );
        assert_eq!(Header::parse(&tiled.to_bytes().unwrap()), Some(tiled));
    }

    #[test]
    fn tiles_are_z_ordered_with_x_in_the_low_bit() {
        let order: Vec<_> = [
            (0, 0),
            (1, 0),
            (0, 1),
            (1, 1),
            (2, 0),
            (0, 2),
            (7, 7),
            (8, 0),
            (0, 8),
        ]
        .iter()
        .map(|&(x, y)| tiled_index(x, y, 16))
        .collect();
        assert_eq!(order, [0, 1, 2, 3, 4, 8, 63, 64, 128]);
    }

    #[test]
    fn texels_are_abgr_or_16_bit_rounded_to_the_nearest_level() {
        let one = |format: Format, rgba: [u8; 4]| {
            let mut out = vec![0; 2 * format.texel_bytes()];
            format.put(&mut out, 1, rgba);
            out[format.texel_bytes()..].to_vec()
        };
        let half = |out: Vec<u8>| u16::from_le_bytes(out.try_into().unwrap());
        assert_eq!(one(Format::Rgba8, [1, 2, 3, 4]), [4, 3, 2, 1]);
        assert_eq!(
            half(one(Format::Rgb565, [255, 128, 0, 0])),
            31 << 11 | 32 << 5
        );
        assert_eq!(
            half(one(Format::Rgba5551, [0, 255, 8, 128])),
            31 << 6 | 1 << 1 | 1
        );
        assert_eq!(
            half(one(Format::Rgba4, [17, 0, 255, 127])),
            1 << 12 | 15 << 4 | 7
        );
    }

    #[test]
    fn the_alpha_picks_the_format() {
        assert_eq!(Format::for_alpha([255, 255]), Format::Rgb565);
        assert_eq!(Format::for_alpha([255, 0]), Format::Rgba5551);
        assert_eq!(Format::for_alpha([255, 0, 7]), Format::Rgba4);
    }
}
