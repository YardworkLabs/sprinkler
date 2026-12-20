use std::path::Path;

pub fn frame_list(list: &str) -> Vec<u64> {
    list.split(',')
        .filter_map(|n| n.trim().parse().ok())
        .collect()
}

pub fn tga(width: u16, height: u16, rgb: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u8> {
    let mut out = Vec::with_capacity(18 + usize::from(width) * usize::from(height) * 4);
    let [w0, w1] = width.to_le_bytes();
    let [h0, h1] = height.to_le_bytes();
    out.extend_from_slice(&[0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, w0, w1, h0, h1, 32, 0x28]);
    for y in 0..usize::from(height) {
        for x in 0..usize::from(width) {
            let [r, g, b] = rgb(x, y);
            out.extend_from_slice(&[b, g, r, 255]);
        }
    }
    out
}

pub fn save(path: &Path, tga: &[u8]) {
    let written = match path.parent() {
        Some(dir) => std::fs::create_dir_all(dir).and_then(|()| std::fs::write(path, tga)),
        None => std::fs::write(path, tga),
    };
    match written {
        Ok(()) => log::info!("dumped {}", path.display()),
        Err(e) => log::warn!("could not dump {}: {e}", path.display()),
    }
}
