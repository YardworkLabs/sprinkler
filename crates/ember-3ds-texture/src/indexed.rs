use std::fs::File;
use std::io::{self, Read};
use std::sync::OnceLock;

use ember_pack::blocks::{self, Asset, BLOCK, BlockDecoder};

pub const MAGIC: &[u8; 8] = b"E3DIDX01";
pub const LZ4_PAGE_TAG: u8 = 0;
pub const INDEXED_PAGE_TAG: u8 = 1;
const TILE: usize = 128;

static LZ4: OnceLock<BlockDecoder> = OnceLock::new();

pub fn set_lz4_decoder(decoder: BlockDecoder) {
    let _ = LZ4.set(decoder);
}

fn lz4(src: &[u8], out: &mut [u8]) -> Option<()> {
    LZ4.get().copied().unwrap_or(blocks::decode)(src, out)
}

pub fn open(mut file: File) -> io::Result<Asset> {
    let mut magic = [0; 8];
    file.read_exact(&mut magic)?;
    if &magic == blocks::MAGIC {
        return Asset::with_decoder(file, blocks::MAGIC, lz4);
    }
    Asset::with_decoder(file, MAGIC, decode)
}

fn decode(src: &[u8], out: &mut [u8]) -> Option<()> {
    match src.split_first()? {
        (&LZ4_PAGE_TAG, bytes) => lz4(bytes, out),
        (&INDEXED_PAGE_TAG, bytes) => {
            let size = usize::from(u16::from_le_bytes(bytes.get(..2)?.try_into().ok()?));
            if size > BLOCK || size >= out.len() {
                return None;
            }
            let mut page = vec![0; size];
            lz4(&bytes[2..], &mut page)?;
            expand(&page, out)
        }
        _ => None,
    }
}

fn expand(mut page: &[u8], out: &mut [u8]) -> Option<()> {
    if !out.len().is_multiple_of(TILE) || out.len() > BLOCK {
        return None;
    }
    let colors = usize::from(*page.split_off_first()?) + 1;
    let palette = page.split_off(..colors * 2)?;
    let map = page.split_off(..out.len() / TILE * 2)?;
    let stride = if colors <= 16 { 32 } else { 64 };
    if !page.len().is_multiple_of(stride) {
        return None;
    }
    let mut first = [u16::MAX; 256];
    let palette = palette.as_chunks::<2>().0;
    for (n, entry) in map.as_chunks::<2>().0.iter().enumerate() {
        let id = usize::from(entry[0]);
        let at = n * TILE;
        if entry[1] == 0 {
            if first[id] != u16::MAX {
                let from = usize::from(first[id]);
                out.copy_within(from..from + TILE, at);
                continue;
            }
            first[id] = at as u16;
        }
        let flip = match entry[1] {
            0 => 0,
            1 => 21,
            2 => 42,
            3 => 63,
            _ => return None,
        };
        let dst = out[at..at + TILE].as_chunks_mut::<2>().0;
        if stride == 32 {
            let tile = page.as_chunks::<32>().0.get(id)?;
            for (i, pair) in dst.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let v = tile[i ^ (flip >> 1)];
                let a = *palette.get(usize::from(v & 15))?;
                let b = *palette.get(usize::from(v >> 4))?;
                pair[flip & 1] = a;
                pair[1 ^ (flip & 1)] = b;
            }
        } else {
            let tile = page.as_chunks::<64>().0.get(id)?;
            for (i, pixel) in dst.iter_mut().enumerate() {
                *pixel = *palette.get(usize::from(tile[i ^ flip]))?;
            }
        }
    }
    Some(())
}

#[cfg(feature = "cook")]
pub fn encode(src: &[u8]) -> Option<Vec<u8>> {
    use std::collections::HashMap;
    if src.is_empty() || !src.len().is_multiple_of(TILE) || src.len() > BLOCK {
        return None;
    }
    let mut colors = HashMap::new();
    let mut page = vec![0];
    let mut indices = Vec::with_capacity(src.len() / 2);
    for pixel in src.as_chunks::<2>().0.iter() {
        let next = colors.len();
        let id = colors.entry(pixel).or_insert_with(|| {
            page.extend_from_slice(pixel);
            next
        });
        indices.push(u8::try_from(*id).ok()?);
    }
    page[0] = (colors.len() - 1) as u8;
    let mut dictionary = HashMap::<[u8; 64], u8>::new();
    let mut data = Vec::new();
    for tile in indices.as_chunks::<64>().0.iter() {
        let found = [0, 21, 42, 63]
            .into_iter()
            .enumerate()
            .find_map(|(flags, mask)| {
                let key = std::array::from_fn(|i| tile[i ^ mask]);
                dictionary.get(&key).map(|id| [*id, flags as u8])
            });
        if let Some(entry) = found {
            page.extend_from_slice(&entry);
        } else {
            let id = dictionary.len() as u8;
            dictionary.insert(*tile, id);
            page.extend_from_slice(&[id, 0]);
            if colors.len() <= 16 {
                data.extend(tile.as_chunks::<2>().0.iter().map(|p| p[0] | p[1] << 4));
            } else {
                data.extend_from_slice(tile);
            }
        }
    }
    page.extend_from_slice(&data);
    (page.len() < src.len()).then_some(page)
}

#[cfg(all(test, feature = "cook"))]
mod tests {
    use super::*;
    #[test]
    fn packed_nibbles_flip_and_reject_corrupt_pages() {
        let src: Vec<_> = [0, 21, 42, 63, 0]
            .into_iter()
            .flat_map(|mask| (0..64).flat_map(move |i| (((i ^ mask) % 13) as u16).to_le_bytes()))
            .collect();
        let page = encode(&src).unwrap();
        assert_eq!(page.len(), 1 + 26 + 10 + 32);
        let mut out = vec![0; src.len()];
        expand(&page, &mut out).unwrap();
        assert_eq!(out, src);
        for (at, value) in [(28, 4), (37, 255), (27, 1)] {
            let mut bad = page.clone();
            bad[at] = value;
            assert!(expand(&bad, &mut out).is_none());
        }
        for bad in [&[][..], &[2], &[1, 0], &[1, 255, 255], &[0, 255]] {
            assert!(decode(bad, &mut out).is_none());
        }
    }

    #[test]
    fn exact_palette_boundaries_and_mirrors() {
        for colors in [1, 16, 17, 256, 257] {
            let src: Vec<_> = (0..BLOCK / 2)
                .flat_map(|i| ((i % colors) as u16).to_le_bytes())
                .collect();
            let page = encode(&src);
            if colors > 256 {
                assert!(page.is_none());
                continue;
            }
            let mut out = vec![0; BLOCK];
            expand(&page.unwrap(), &mut out).unwrap();
            assert_eq!(src, out);
        }
        let src: Vec<_> = [0, 21, 42, 63]
            .into_iter()
            .flat_map(|mask| (0..64).flat_map(move |i| ((i ^ mask) as u16).to_le_bytes()))
            .collect();
        let mut page = encode(&src).unwrap();
        assert_eq!(page.len(), 1 + 128 + 8 + 64);
        let mut out = vec![0; src.len()];
        expand(&page, &mut out).unwrap();
        assert_eq!(src, out);
        for n in 0..page.len() {
            assert!(expand(&page[..n], &mut out).is_none());
        }
        page[129] = 1;
        assert!(expand(&page, &mut out).is_none());
    }
}
