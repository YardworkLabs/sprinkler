use ember_3ds_texture::BLOCK_FILE_EXTENSIONS;
use ember_pack::blocks::{MAGIC, compress_block, pack, pack_with};
use std::{fs, io, path::Path};

fn holds_blocks(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        BLOCK_FILE_EXTENSIONS
            .iter()
            .any(|b| b.eq_ignore_ascii_case(e))
    })
}

pub fn pack_texture(src: &[u8], indexed: bool) -> io::Result<Option<Vec<u8>>> {
    use ember_3ds_texture::indexed::{self, INDEXED_PAGE_TAG, LZ4_PAGE_TAG};
    let plain = pack(src)?;
    if !indexed {
        return Ok(plain);
    }
    let paged = pack_with(src, indexed::MAGIC, |block| {
        let lz4 = compress_block(block);
        let mut out = vec![LZ4_PAGE_TAG];
        out.extend_from_slice(&lz4);
        if let Some(page) = indexed::encode(block) {
            let compressed = compress_block(&page);
            if compressed.len() + 3 < lz4.len().min(block.len()) {
                out = vec![INDEXED_PAGE_TAG];
                out.extend_from_slice(&(page.len() as u16).to_le_bytes());
                out.extend_from_slice(&compressed);
            }
        }
        Ok(out)
    })?;
    Ok(match (plain, paged) {
        (Some(plain), Some(paged)) if paged.len() < plain.len() => Some(paged),
        (None, paged) => paged,
        (plain, _) => plain,
    })
}

pub fn binaries(root: &Path) -> io::Result<(u64, u64)> {
    let (mut original, mut stored) = (0, 0);
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            let (a, b) = binaries(&path)?;
            original += a;
            stored += b;
        } else if entry.file_type()?.is_file() && holds_blocks(&path) {
            let data = fs::read(&path)?;
            if data.starts_with(MAGIC) {
                let asset = ember_pack::blocks::Asset::open(&path)?;
                original += asset.len();
                stored += data.len() as u64;
                continue;
            }
            original += data.len() as u64;
            if let Some(bytes) = pack(&data)? {
                stored += bytes.len() as u64;
                fs::write(path, bytes)?;
            } else {
                stored += data.len() as u64;
            }
        }
    }
    Ok((original, stored))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ember_pack::blocks::{Asset, BLOCK};
    #[test]
    fn random_reads_match_mixed_raw_and_compressed_blocks() {
        let mut data = vec![9; BLOCK * 3 + 17];
        let mut seed = 43u32;
        for b in &mut data[BLOCK..2 * BLOCK] {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            *b = seed as u8;
        }
        assert!(pack(&data[BLOCK..2 * BLOCK]).unwrap().is_none());
        let root = std::env::temp_dir().join(format!("ember-seek-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("level.bin");
        fs::write(&path, &data).unwrap();
        let sizes = binaries(&root).unwrap();
        assert_eq!(sizes, binaries(&root).unwrap());
        assert!(sizes.1 < sizes.0);
        let mut file = Asset::open(&path).unwrap();
        assert_eq!(file.len(), data.len() as u64);
        for (start, n) in [
            (0, data.len()),
            (BLOCK - 1, 4),
            (BLOCK + 10, BLOCK + 17),
            (3 * BLOCK, 50),
            (20, 9),
            (30, 99),
            (0, 0),
            (data.len() + 1, 4),
        ] {
            let mut buf = vec![0; n];
            let got = file.read_at(start as u64, &mut buf).unwrap();
            assert_eq!(got, n.min(data.len().saturating_sub(start)));
            assert_eq!(
                &buf[..got],
                &data[start.min(data.len())..(start + n).min(data.len())]
            );
        }
        drop(file);
        let mut damaged = fs::read(&path).unwrap();
        damaged[16..20].fill(0);
        fs::write(&path, &damaged).unwrap();
        assert!(Asset::open(&path).is_err());
        fs::write(&path, &damaged[..10]).unwrap();
        assert!(Asset::open(&path).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
