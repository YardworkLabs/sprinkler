use ember_3ds_texture::{Format, Header};
use std::{
    collections::HashMap,
    fs, io,
    path::{Component, Path},
};

fn number(text: &str) -> io::Result<u32> {
    text.parse().map_err(|_| io::ErrorKind::InvalidData.into())
}

pub fn cook(root: &Path, path: &str) -> Result<(), Box<dyn std::error::Error>> {
    if path.is_empty()
        || Path::new(path)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("expected relative image path".into());
    }
    let input = root.join(path);
    let list = root.join(format!("{path}.frames"));
    let text = fs::read_to_string(&list)?;
    let mut lines = text.lines();
    let mut grid = lines
        .next()
        .ok_or("missing grid")?
        .split_whitespace()
        .map(number);
    let cols = grid.next().ok_or("no columns")??;
    let rows = grid.next().ok_or("no rows")??;
    if grid.next().is_some()
        || !(1..=511).contains(&cols)
        || !(1..=511).contains(&rows)
        || cols * rows >= 131072
    {
        return Err("invalid animation grid".into());
    }
    let image = image::open(&input)?.into_rgba8();
    let format = Format::for_alpha(image.pixels().map(|p| p[3]));
    let texels = format!("{path}.pica.lz4");
    let header = Header {
        format,
        width: cols * 128,
        height: rows * 128,
        image_width: (cols * 128) as u16,
        image_height: (rows * 128) as u16,
        texture_width: 128,
        texture_height: 128,
        texels: &texels,
    };
    let mut out = vec![0u8; (cols * rows) as usize * 16];
    let mut block = Vec::new();
    let mut entries = Vec::new();
    let mut seen = HashMap::new();
    let mut previous = None;
    let mut count = 0;
    let mut aliases = Vec::new();
    for (tile, line) in lines.enumerate() {
        let [group, x, y, w, h]: [u32; 5] = line
            .split_whitespace()
            .map(number)
            .collect::<io::Result<Vec<_>>>()?
            .try_into()
            .map_err(|_| "expected group x y width height")?;
        if tile >= (cols * rows) as usize
            || !(1..=128).contains(&w)
            || !(1..=128).contains(&h)
            || x.saturating_add(w) > image.width()
            || y.saturating_add(h) > image.height()
        {
            return Err(format!("invalid frame {tile}").into());
        }
        if previous != Some(group) {
            flush(&mut block, &mut entries, &mut out)?;
            seen.clear();
            previous = Some(group);
        }
        let mut pixels = vec![0; (w * h * 2) as usize];
        for j in 0..h {
            for i in 0..w {
                format.put(
                    &mut pixels,
                    (j * w + i) as usize,
                    image.get_pixel(x + i, y + j).0,
                );
            }
        }
        let at = 16 * tile;
        let key = (w, h, pixels);
        if let Some(&original) = seen.get(&key) {
            aliases.push((at, original));
        } else {
            if block.len() + key.2.len() > 65536 {
                flush(&mut block, &mut entries, &mut out)?;
            }
            out[at + 12..at + 14].copy_from_slice(&(block.len() as u16).to_le_bytes());
            out[at + 14] = w as u8;
            out[at + 15] = h as u8;
            entries.push(at);
            block.extend_from_slice(&key.2);
            seen.insert(key, at);
        }
        count += 1;
    }
    if count == 0 {
        return Err("empty animation".into());
    }
    flush(&mut block, &mut entries, &mut out)?;
    for (at, original) in aliases {
        out.copy_within(original..original + 16, at);
    }
    fs::write(root.join(&texels), &out)?;
    fs::write(input, header.to_bytes()?)?;
    fs::remove_file(list)?;
    println!(
        "{path}: {count} poses, {} bytes with animation index",
        out.len()
    );
    Ok(())
}

fn flush(block: &mut Vec<u8>, entries: &mut Vec<usize>, out: &mut Vec<u8>) -> io::Result<()> {
    if block.is_empty() {
        return Ok(());
    }
    let encoded = ember_pack::blocks::compress_block(block);
    let offset = u32::try_from(out.len()).map_err(|_| io::ErrorKind::InvalidData)?;
    for at in entries.drain(..) {
        out[at..at + 4].copy_from_slice(&offset.to_le_bytes());
        out[at + 4..at + 8].copy_from_slice(&(encoded.len() as u32).to_le_bytes());
        out[at + 8..at + 12].copy_from_slice(&(block.len() as u32).to_le_bytes());
    }
    out.extend(encoded);
    block.clear();
    Ok(())
}

#[test]
fn dedup_is_per_group_and_blocks_split_before_exceeding_64k() {
    use image::{Rgba, RgbaImage};
    let root = std::env::temp_dir().join(format!("ember-animation-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("test.png");
    RgbaImage::from_fn(384, 128, |x, _| Rgba([(x / 128 * 80) as u8, 0, 0, 255]))
        .save(&path)
        .unwrap();
    let manifest = root.join("test.png.frames");
    fs::write(&manifest, "5 1\n0 0 0 129 1\n").unwrap();
    assert!(cook(&root, "test.png").is_err());
    fs::write(
        &manifest,
        "5 1\n0 0 0 128 128\n0 128 0 128 128\n0 256 0 128 128\n0 0 0 128 128\n1 0 0 128 128\n",
    )
    .unwrap();
    cook(&root, "test.png").unwrap();
    let bytes = fs::read(path).unwrap();
    let header = Header::parse(&bytes).unwrap();
    assert_eq!(header.tiles(), (5, 1));
    let data = fs::read(root.join(header.texels)).unwrap();
    assert_eq!(&data[0..4], &data[16..20]);
    assert_ne!(&data[0..4], &data[32..36]);
    assert_eq!(&data[0..16], &data[48..64]);
    assert_ne!(&data[0..4], &data[64..68]);
    assert!(!manifest.exists());
    fs::remove_dir_all(root).unwrap();
}
