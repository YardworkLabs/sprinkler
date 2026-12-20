use ember_3ds_texture::{Header, tiled_index};
use std::io::{self, Read, Seek, SeekFrom};

const INVALID: io::ErrorKind = io::ErrorKind::InvalidData;

use ember_pack::blocks::decode;

#[derive(Default)]
pub(super) struct Block {
    path: String,
    offset: usize,
    pixels: Vec<u8>,
}

pub(super) fn read(
    block: &mut Block,
    file: &mut (impl Read + Seek),
    header: &Header,
    tile: u32,
    out: &mut [u8],
) -> io::Result<()> {
    let (cols, rows) = header.tiles();
    if tile >= cols * rows
        || header.texture_width != 128
        || header.texture_height != 128
        || header.format.texel_bytes() != 2
        || out.len() != 128 * 128 * 2
    {
        return Err(INVALID.into());
    }
    let mut row = [0; 16];
    file.seek(SeekFrom::Start(u64::from(tile) * 16))?;
    file.read_exact(&mut row)?;
    let word = |i: usize| u32::from_le_bytes(row[i..i + 4].try_into().unwrap()) as usize;
    let (start, size, raw) = (word(0), word(4), word(8));
    let offset = usize::from(u16::from_le_bytes([row[12], row[13]]));
    let (w, h) = (usize::from(row[14]), usize::from(row[15]));
    if start < (cols * rows) as usize * 16
        || raw > 65536
        || size > raw + raw / 255 + 16
        || !(1..=128).contains(&w)
        || !(1..=128).contains(&h)
        || offset + 2 * w * h > raw
    {
        return Err(INVALID.into());
    }
    if block.offset != start || block.path != header.texels || block.pixels.len() != raw {
        file.seek(SeekFrom::Start(start as u64))?;
        let mut encoded = vec![0; size];
        file.read_exact(&mut encoded)?;
        block.offset = 0;
        block.pixels.resize(raw, 0);
        decode(&encoded, &mut block.pixels).ok_or(INVALID)?;
        block.path.clear();
        block.path.push_str(header.texels);
        block.offset = start;
    }
    let pixels = &block.pixels;
    out.fill(0);
    for y in 0..h {
        for x in 0..w {
            let dst = 2 * tiled_index(x as u32, y as u32, 128);
            let src = offset + 2 * (y * w + x);
            out[dst..dst + 2].copy_from_slice(&pixels[src..src + 2]);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ember_3ds_texture::Format;
    use std::io::Cursor;

    #[test]
    fn overlapping_matches_and_invalid_blocks() {
        let mut dst = [0; 14];
        let encoded = [0x14, 3, 1, 0, 0x50, 1, 2, 3, 4, 5];
        decode(&encoded, &mut dst).unwrap();
        assert_eq!(dst, [3, 3, 3, 3, 3, 3, 3, 3, 3, 1, 2, 3, 4, 5]);
        for n in 0..encoded.len() {
            assert!(decode(&encoded[..n], &mut dst).is_none());
        }
        for bad in [
            &[0x10, 1, 0, 0][..],
            &[0x10, 1, 2, 0],
            &[0xf0, 255],
            &[0x1f, 1, 1, 0, 255],
        ] {
            assert!(decode(bad, &mut dst).is_none());
        }
        assert!(decode(&encoded, &mut dst[..13]).is_none());
    }

    #[test]
    fn tiles_share_a_block_and_truncated_reads_do_not_poison_it() {
        let header = Header {
            format: Format::Rgba5551,
            width: 256,
            height: 128,
            image_width: 256,
            image_height: 128,
            texture_width: 128,
            texture_height: 128,
            texels: "a.png.pica.lz4",
        };
        let row = [32, 0, 0, 0, 9, 0, 0, 0, 8, 0, 0, 0, 0, 0, 1, 2];
        let mut file = Cursor::new([&row[..], &row, &[0x80, 1, 2, 3, 4, 5, 6, 7, 8]].concat());
        file.get_mut()[28] = 4;
        let mut block = Block::default();
        let mut dst = vec![255; 32768];
        read(&mut block, &mut file, &header, 1, &mut dst).unwrap();
        assert_eq!(&dst[..6], &[5, 6, 0, 0, 7, 8]);
        file.get_mut().truncate(32);
        read(&mut block, &mut file, &header, 0, &mut dst).unwrap();
        assert_eq!(&dst[..6], &[1, 2, 0, 0, 3, 4]);
        let other = Header {
            texels: "b.png.pica.lz4",
            ..header
        };
        assert!(read(&mut block, &mut file, &other, 0, &mut dst).is_err());
        assert!(read(&mut block, &mut file, &header, 2, &mut dst).is_err());
        file.get_mut()[12] = 8;
        assert!(read(&mut block, &mut file, &header, 0, &mut dst).is_err());
    }
}
