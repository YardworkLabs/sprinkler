mod animation;
mod blocks;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use ember_3ds_texture::{Format, Header, MAGIC, TEXELS_SUFFIX, tiled_index};
use image::imageops::{self, FilterType};
use image::{ImageBuffer, Rgba, RgbaImage};

const USAGE: &str = "ember-3ds-cook [--max-side N] [--scale [GLOB=]F] [--snap F] [--nearest] [--full GLOB] [--tile GLOB[=SIDE]] [--tile-side N] [--animation PATH] [--no-lz4] [--indexed] [--indexed-limit KiB] [--page GLOB] DIR

Replaces every PNG, JPEG and WebP under DIR with a texture the 3DS GPU takes as it is: scaled by
--scale (default 1), shrunk to fit --max-side (default 1024, at most 1024), padded to powers of
two, 16-bit (RGB565, RGB5A1 or RGBA4 by what the source alpha holds) and tiled. Each image's path
keeps a small header with its original size. The texels go next to it in <path>.pica.
Run only on a staging copy. Ordinary textures and .bin/.dat files use independent 32 KiB blocks
when the compressed file is smaller. Use Ember's asset reader to access the original bytes.

--indexed  try lossless 4/8-bit palettes and mirrored 8x8 tile reuse inside seekable LZ4 pages.
--indexed-limit KiB
           keep ordinary LZ4 for GPU uploads above this size to bound palette expansion work.
--page GLOB
           cut matching sheets even below --max-side, using --tile-side or a matching --tile size.
--no-lz4   disable automatic seekable LZ4 for .pica textures and .bin/.dat files.
           Animation sheets selected with --animation keep their own grouped format.
--animation PATH
           pack PATH at source resolution before applying ordinary image rules (repeatable).
           PATH.frames starts with columns and rows, then one line per 128x128 virtual tile in row
           order: group x y width height. All fields are decimal integers separated by spaces.
           Sample each crop at its tile origin in the virtual grid. Remap game UVs before cooking.
           Consecutive tiles with the same group share LZ4 blocks up to 64 KiB and identical crops
           share storage. The cooker consumes PATH.frames and writes PATH.pica.lz4 beside PATH.
--scale GLOB=F
           images whose path under DIR matches GLOB scale by F instead: the size they are drawn at, over
           their source size (repeatable, the first match wins; * matches any run of characters)
--full GLOB
           --scale GLOB=1: pixel art drawn at or above its source size
--snap F   a side at most F over a power of two (0.25: 25%) shrinks to it instead of doubling the
           texture; the other side keeps its size (default 0). Images kept at their source size do not snap
--nearest  scale by dropping texels instead of averaging them
--tile GLOB[=SIDE]
           images matching GLOB that come out larger than --max-side are cut into tiles instead of
           shrinking, and the shell loads only the tiles a draw touches. SIDE sets their size, N or WxH
           (default --tile-side). The shell cuts a 3D mesh along the tile edges, a draw for each run of
           its triangles in one tile, so atlases that meshes sample whole take larger tiles (repeatable)
--tile-side N
           the tiles' side, a power of two from 8 to 1024 (default 128)";

struct Options {
    animations: Vec<String>,
    raw: bool,
    indexed: bool,
    indexed_limit: usize,
    pages: Vec<String>,
    max_side: u32,
    scale: f64,
    scales: Vec<(String, f64)>,
    snap: f64,
    nearest: bool,
    tile: Vec<(String, Option<(u32, u32)>)>,
    tile_side: u32,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            indexed: false,
            indexed_limit: usize::MAX,
            pages: Vec::new(),
            raw: false,
            animations: Vec::new(),
            max_side: 1024,
            scale: 1.0,
            scales: Vec::new(),
            snap: 0.0,
            nearest: false,
            tile: Vec::new(),
            tile_side: 128,
        }
    }
}

#[derive(Default)]
struct Totals {
    images: usize,
    source: usize,
    cooked: usize,
    failed: usize,
}

fn main() -> ExitCode {
    let mut options = Options::default();
    let mut root = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let value = |args: &mut dyn Iterator<Item = String>| args.next().unwrap_or_default();
        match arg.as_str() {
            "--indexed-limit" => {
                let Some(limit) = value(&mut args)
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| n.checked_mul(1024))
                    .filter(|n| *n > 0)
                else {
                    return usage("--indexed-limit takes a positive number of KiB");
                };
                options.indexed_limit = limit;
            }
            "--indexed" => options.indexed = true,
            "--page" => options.pages.push(value(&mut args)),
            "--no-lz4" => options.raw = true,
            "--animation" => options.animations.push(value(&mut args)),
            "--max-side" => options.max_side = value(&mut args).parse().unwrap_or(0),
            "--scale" => {
                let value = value(&mut args);
                match value.rsplit_once('=') {
                    Some((glob, scale)) => options
                        .scales
                        .push((glob.into(), scale.parse().unwrap_or(0.0))),
                    None => options.scale = value.parse().unwrap_or(0.0),
                }
            }
            "--snap" => options.snap = value(&mut args).parse().unwrap_or(-1.0),
            "--nearest" => options.nearest = true,
            "--full" => options.scales.push((value(&mut args), 1.0)),
            "--tile" => match tile(&value(&mut args)) {
                Some(tile) => options.tile.push(tile),
                None => return usage("--tile SIDE takes N or WxH, powers of two from 8 to 1024"),
            },
            "--tile-side" => options.tile_side = value(&mut args).parse().unwrap_or(0),
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            _ if root.is_none() && !arg.starts_with('-') => root = Some(PathBuf::from(arg)),
            _ => return usage(&format!("unknown argument '{arg}'")),
        }
    }
    let Some(root) = root else {
        return usage("no DIR");
    };
    if !(8..=1024).contains(&options.max_side) {
        return usage("--max-side takes 8 to 1024");
    }
    if !std::iter::once(options.scale)
        .chain(options.scales.iter().map(|(_, s)| *s))
        .all(|s| s > 0.0 && s <= 1.0)
    {
        return usage("--scale takes a number above 0, up to 1");
    }
    if !(0.0..=1.0).contains(&options.snap) {
        return usage("--snap takes a number from 0 to 1");
    }
    if !((8..=1024).contains(&options.tile_side) && options.tile_side.is_power_of_two()) {
        return usage("--tile-side takes a power of two from 8 to 1024");
    }
    if options
        .scales
        .iter()
        .map(|(glob, _)| glob)
        .chain(options.tile.iter().map(|(glob, _)| glob))
        .chain(&options.pages)
        .any(String::is_empty)
    {
        return usage("--scale GLOB=F, --full, --page and --tile take a path pattern");
    }
    for path in &options.animations {
        if let Err(e) = animation::cook(&root, path) {
            eprintln!("ember-3ds-cook: {path}: {e}");
            return ExitCode::FAILURE;
        }
    }
    if !options.raw {
        match blocks::binaries(&root) {
            Ok((raw, packed)) => println!("binary assets: {raw} to {packed} bytes"),
            Err(e) => {
                eprintln!("ember-3ds-cook: binary assets: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    let mut files = Vec::new();
    if let Err(e) = images(&root, &mut files) {
        eprintln!("ember-3ds-cook: {}: {e}", root.display());
        return ExitCode::FAILURE;
    }
    let started = Instant::now();
    let next = AtomicUsize::new(0);
    let totals = Mutex::new(Totals::default());
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let result = cook(&root, path, &options);
                    let mut totals = totals.lock().unwrap();
                    match result {
                        Ok(Some((source, cooked))) => {
                            totals.images += 1;
                            totals.source += source;
                            totals.cooked += cooked;
                        }
                        Ok(None) => {}
                        Err(e) => {
                            eprintln!("ember-3ds-cook: {}: {e}, left as it is", path.display());
                            totals.failed += 1;
                        }
                    }
                }
            });
        }
    });
    let totals = totals.into_inner().unwrap();
    let mib = |bytes: usize| bytes as f64 / f64::from(1 << 20);
    println!(
        "cooked {} image(s) in {:.1} s: {:.1} MiB of RGBA8 to {:.1} MiB of texture{}",
        totals.images,
        started.elapsed().as_secs_f64(),
        mib(totals.source),
        mib(totals.cooked),
        if totals.failed > 0 {
            format!(", {} left as they are", totals.failed)
        } else {
            String::new()
        }
    );
    ExitCode::SUCCESS
}

fn usage(why: &str) -> ExitCode {
    eprintln!("ember-3ds-cook: {why}\n\n{USAGE}");
    ExitCode::from(2)
}

fn images(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            images(&path, out)?;
        } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            ["png", "jpg", "jpeg", "webp"]
                .iter()
                .any(|x| e.eq_ignore_ascii_case(x))
        }) {
            out.push(path);
        }
    }
    Ok(())
}

fn cook(root: &Path, path: &Path, options: &Options) -> Result<Option<(usize, usize)>, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if bytes.starts_with(&MAGIC) {
        return Ok(None);
    }
    let source = image::load_from_memory(&bytes)
        .map_err(|e| e.to_string())?
        .into_rgba8();
    let (width, height) = source.dimensions();
    let format = Format::for_alpha(source.pixels().map(|p| p[3]));
    let relative = path.strip_prefix(root).map_err(|e| e.to_string())?;
    let relative = relative
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    let scale = scale_of(options, &relative);
    let tile = options
        .tile
        .iter()
        .find(|(glob, _)| matches(glob, &relative))
        .map(|&(_, side)| side.unwrap_or((options.tile_side, options.tile_side)));
    let page = options.pages.iter().any(|glob| matches(glob, &relative));
    let tiled = page || tile.is_some();
    let (image_width, image_height) = fit(width, height, scale, tiled, options);
    if !tiled && (f64::from(width.max(height)) * scale).round() > f64::from(options.max_side) {
        eprintln!(
            "ember-3ds-cook: {relative}: {width}x{height} at {scale} shrinks to {image_width}x{image_height} to fit one texture (--tile cuts it instead)"
        );
    }
    if image_width > u32::from(u16::MAX) || image_height > u32::from(u16::MAX) {
        return Err(format!("{image_width}x{image_height} is too large to tile"));
    }
    let image = if (image_width, image_height) == (width, height) {
        source
    } else if options.nearest {
        imageops::resize(&source, image_width, image_height, FilterType::Nearest)
    } else {
        shrink(&source, image_width, image_height)
    };
    let texels = format!("{relative}{TEXELS_SUFFIX}");
    let cut = page || image_width.max(image_height) > options.max_side;
    let (cut_width, cut_height) = tile.unwrap_or((options.tile_side, options.tile_side));
    let side = |n: u32, tile: u32| {
        let side = n.next_power_of_two().max(8);
        if cut { side.min(tile) } else { side }
    };
    let header = Header {
        format,
        width,
        height,
        image_width: image_width as u16,
        image_height: image_height as u16,
        texture_width: side(image_width, cut_width) as u16,
        texture_height: side(image_height, cut_height) as u16,
        texels: &texels,
    };
    let header_bytes = header.to_bytes()?;
    let mut out = vec![0; header.texel_bytes()];
    let (columns, rows) = header.tiles();
    let (tile_width, tile_height) = (
        u32::from(header.texture_width),
        u32::from(header.texture_height),
    );
    let tile_texels = (tile_width * tile_height) as usize;
    for (tile, (row, column)) in (0..rows)
        .flat_map(|row| (0..columns).map(move |column| (row, column)))
        .enumerate()
    {
        for y in 0..tile_height {
            for x in 0..tile_width {
                let texel = image
                    .get_pixel(
                        (column * tile_width + x).min(image_width - 1),
                        (row * tile_height + y).min(image_height - 1),
                    )
                    .0;
                format.put(
                    &mut out,
                    tile * tile_texels + tiled_index(x, y, tile_width),
                    texel,
                );
            }
        }
    }
    let mut texel_path = path.as_os_str().to_owned();
    texel_path.push(TEXELS_SUFFIX);
    let indexed = options.indexed && header.tile_bytes() <= options.indexed_limit;
    let packed = if options.raw {
        None
    } else {
        blocks::pack_texture(&out, indexed).map_err(|e| e.to_string())?
    };
    let out = packed.as_deref().unwrap_or(&out);
    std::fs::write(&texel_path, out).map_err(|e| e.to_string())?;
    std::fs::write(path, header_bytes).map_err(|e| e.to_string())?;
    Ok(Some((width as usize * height as usize * 4, out.len())))
}

fn fit(width: u32, height: u32, scale: f64, tiled: bool, options: &Options) -> (u32, u32) {
    let scaled = |n: u32| ((f64::from(n) * scale).round() as u32).max(1);
    let (width, height) = (scaled(width), scaled(height));
    let long = u64::from(width.max(height));
    if (tiled && long > u64::from(options.max_side))
        || (scale >= 1.0 && long <= u64::from(options.max_side))
    {
        return (width, height);
    }
    let (width, height) = if long <= u64::from(options.max_side) {
        (width, height)
    } else {
        let fit =
            |n: u32| ((u64::from(n) * u64::from(options.max_side) + long / 2) / long).max(1) as u32;
        (fit(width), fit(height))
    };
    let snap = |n: u32| {
        let below = 1 << n.ilog2();
        if below >= 8 && f64::from(n) <= f64::from(below) * (1.0 + options.snap) {
            below
        } else {
            n
        }
    };
    (snap(width), snap(height))
}

fn tile(value: &str) -> Option<(String, Option<(u32, u32)>)> {
    let Some((glob, size)) = value.rsplit_once('=') else {
        return Some((value.into(), None));
    };
    let (width, height) = size.split_once('x').unwrap_or((size, size));
    let side = |n: &str| {
        n.parse::<u32>()
            .ok()
            .filter(|n| (8..=1024).contains(n) && n.is_power_of_two())
    };
    Some((glob.into(), Some((side(width)?, side(height)?))))
}

fn scale_of(options: &Options, path: &str) -> f64 {
    options
        .scales
        .iter()
        .find(|(glob, _)| matches(glob, path))
        .map_or(options.scale, |&(_, scale)| scale)
}

fn matches(glob: &str, path: &str) -> bool {
    let mut parts = glob.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = path.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

fn shrink(image: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    let premultiplied: ImageBuffer<Rgba<u16>, Vec<u16>> =
        ImageBuffer::from_fn(image.width(), image.height(), |x, y| {
            let [r, g, b, a] = image.get_pixel(x, y).0.map(u16::from);
            Rgba([r * a, g * a, b * a, a * 257])
        });
    let small = imageops::resize(&premultiplied, width, height, FilterType::Triangle);
    RgbaImage::from_fn(width, height, |x, y| {
        let [r, g, b, a] = small.get_pixel(x, y).0.map(u32::from);
        let colour = |c: u32| {
            (c * 257 + a / 2)
                .checked_div(a)
                .map_or(0, |c| c.min(255) as u8)
        };
        Rgba([colour(r), colour(g), colour(b), ((a + 128) / 257) as u8])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_scale_then_shrink_to_fit_keeping_their_aspect() {
        let fit = |width, height, scale, max_side, snap| {
            fit(
                width,
                height,
                scale,
                false,
                &Options {
                    max_side,
                    snap,
                    ..Options::default()
                },
            )
        };
        assert_eq!(fit(4096, 3797, 1.0, 1024, 0.0), (1024, 949));
        assert_eq!(fit(4096, 3797, 0.25, 1024, 0.0), (1024, 949));
        assert_eq!(fit(1000, 600, 0.5, 1024, 0.0), (500, 300));
        assert_eq!(fit(3000, 1, 1.0, 512, 0.0), (512, 1));
        assert_eq!(fit(3, 3, 0.1, 1024, 0.0), (1, 1));
        assert_eq!(
            fit(2048, 1110, 1.0, 1024, 0.1),
            (1024, 512),
            "555 is within 10% of 512"
        );
        assert_eq!(
            fit(1536, 1280, 0.5, 1024, 0.25),
            (768, 512),
            "640 is within 25% of 512, 768 is not"
        );
        assert_eq!(fit(18, 8, 0.5, 1024, 0.5), (8, 4), "no side snaps below 8");
        assert_eq!(
            fit(600, 300, 1.0, 1024, 0.25),
            (600, 300),
            "at its source size an image keeps its texels"
        );
        assert_eq!(fit(1200, 600, 0.5, 1024, 0.25), (512, 256));
    }

    #[test]
    fn the_first_scale_whose_glob_matches_wins_over_the_default() {
        let options = Options {
            scale: 0.5,
            scales: vec![("battle/front.png".into(), 1.0), ("battle/*".into(), 0.25)],
            ..Options::default()
        };
        let scales = ["battle/front.png", "battle/back.png", "interface.png"]
            .map(|path| scale_of(&options, path));
        assert_eq!(scales, [1.0, 0.25, 0.5]);
    }

    #[test]
    fn tiled_images_keep_their_scaled_size_and_only_past_the_largest_side() {
        let options = Options {
            snap: 0.25,
            ..Options::default()
        };
        assert_eq!(fit(4096, 3797, 1.0, true, &options), (4096, 3797));
        assert_eq!(fit(4096, 3797, 0.5, true, &options), (2048, 1899));
        assert_eq!(
            fit(1100, 600, 0.5, true, &options),
            (512, 256),
            "fits in one texture: snapped as before"
        );
    }

    #[test]
    fn small_sheets_can_stream_lossless_indexed_pages() {
        let dir = std::env::temp_dir().join(format!("ember-page-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sprite.png");
        let mut seed = 43u32;
        let image = RgbaImage::from_fn(256, 128, |x, _| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            if x < 128 {
                Rgba([(seed as u8 & 15) * 16, 0, 0, 255])
            } else {
                Rgba([seed as u8, (seed >> 8) as u8, (seed >> 16) as u8, 255])
            }
        });
        image.save(&path).unwrap();
        let mut options = Options {
            indexed: true,
            indexed_limit: 16384,
            pages: vec!["*.png".into()],
            ..Options::default()
        };
        cook(&dir, &path, &options).unwrap().unwrap();
        let stored = std::fs::read(dir.join("sprite.png.pica")).unwrap();
        assert!(!stored.starts_with(ember_3ds_texture::indexed::MAGIC));
        image.save(&path).unwrap();
        options.indexed_limit = 32768;
        cook(&dir, &path, &options).unwrap().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let header = Header::parse(&bytes).unwrap();
        assert_eq!(header.tiles(), (2, 1));
        let data = dir.join(header.texels);
        assert!(
            std::fs::read(&data)
                .unwrap()
                .starts_with(ember_3ds_texture::indexed::MAGIC)
        );
        let mut asset =
            ember_3ds_texture::indexed::open(std::fs::File::open(data).unwrap()).unwrap();
        let mut expected = vec![0; header.texel_bytes()];
        for (x, y, pixel) in image.enumerate_pixels() {
            header.format.put(
                &mut expected,
                (x / 128) as usize * 16384 + tiled_index(x % 128, y, 128),
                pixel.0,
            );
        }
        let mut buf = vec![0; 32000];
        for offset in [33536, 20000, 0] {
            assert_eq!(asset.read_at(offset as u64, &mut buf).unwrap(), buf.len());
            assert_eq!(&expected[offset..offset + buf.len()], &buf);
        }
        drop(asset);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_tile_glob_can_set_its_own_tile_size() {
        assert_eq!(tile("battle/*"), Some(("battle/*".into(), None)));
        assert_eq!(
            tile("scenery.png=256"),
            Some(("scenery.png".into(), Some((256, 256))))
        );
        assert_eq!(
            tile("stages.png=1024x256"),
            Some(("stages.png".into(), Some((1024, 256))))
        );
        assert_eq!(tile("a.png=300"), None, "not a power of two");
        assert_eq!(tile("a.png=2048x8"), None, "past the GPU's largest side");
        let dir = std::env::temp_dir().join(format!("ember-3ds-cook-wide-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("atlas.png");
        RgbaImage::from_fn(40, 20, |_, _| Rgba([9, 9, 9, 255]))
            .save(&path)
            .unwrap();
        let options = Options {
            max_side: 16,
            tile: vec![("atlas.png".into(), Some((32, 8)))],
            ..Options::default()
        };
        let (original, packed) = cook(&dir, &path, &options).unwrap().unwrap();
        assert_eq!(original, 40 * 20 * 4);
        assert!(packed < 2 * 3 * 32 * 8 * 2);
        let mut asset = ember_pack::blocks::Asset::open(&dir.join("atlas.png.pica")).unwrap();
        let mut tile = [0; 512];
        assert_eq!(asset.read_at(5 * 512, &mut tile).unwrap(), tile.len());
        let mut expected = [0; 2];
        Format::Rgb565.put(&mut expected, 0, [9, 9, 9, 255]);
        assert!(tile.as_chunks::<2>().0.iter().all(|p| *p == expected));
        let bytes = std::fs::read(&path).unwrap();
        let header = Header::parse(&bytes).unwrap();
        assert_eq!(
            (header.texture_width, header.texture_height, header.tiles()),
            (32, 8, (2, 3))
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn globs_match_whole_paths_with_stars_for_any_run() {
        for (glob, path, hit) in [
            ("battle/motion-*.png", "battle/motion-front.png", true),
            ("battle/motion-*.png", "battle/motion-.png", true),
            ("battle/motion-*.png", "battle/motion-front.png.pica", false),
            ("battle/motion-*.png", "x/battle/motion-front.png", false),
            ("*/front.png", "regions/north/front.png", true),
            ("*.png", "a.png", true),
            ("a*b*a", "aba", true),
            ("a*a", "a", false),
            ("battle/back.png", "battle/back.png", true),
            ("battle/back.png", "battle/back.png2", false),
        ] {
            assert_eq!(matches(glob, path), hit, "{glob} on {path}");
        }
    }

    #[test]
    fn shrinking_keeps_edge_colours_clean() {
        let image = RgbaImage::from_fn(2, 1, |x, _| {
            if x == 0 {
                Rgba([200, 100, 0, 255])
            } else {
                Rgba([0, 0, 0, 0])
            }
        });
        assert_eq!(shrink(&image, 1, 1).get_pixel(0, 0).0, [200, 100, 0, 128]);
    }

    #[test]
    fn a_cooked_tree_has_headers_at_the_image_paths_and_texels_beside_them() {
        let dir = std::env::temp_dir().join(format!("ember-3ds-cook-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let path = dir.join("sub/sheet.png");
        RgbaImage::from_fn(20, 10, |x, _| Rgba([x as u8, 0, 0, 255]))
            .save(&path)
            .unwrap();
        let options = Options {
            raw: true,
            scale: 0.5,
            ..Options::default()
        };
        assert_eq!(cook(&dir, &path, &options), Ok(Some((800, 16 * 8 * 2))));
        let bytes = std::fs::read(&path).unwrap();
        let header = Header::parse(&bytes).unwrap();
        assert_eq!(
            (
                header.format,
                header.width,
                header.height,
                header.image_width,
                header.image_height
            ),
            (Format::Rgb565, 20, 10, 10, 5)
        );
        assert_eq!(header.texels, "sub/sheet.png.pica");
        assert_eq!(
            std::fs::read(dir.join(header.texels)).unwrap().len(),
            header.texel_bytes()
        );
        assert_eq!(cook(&dir, &path, &options), Ok(None), "cooked before");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_tiled_sheet_keeps_its_full_size_in_tiles_padded_with_their_edge() {
        let dir = std::env::temp_dir().join(format!("ember-3ds-cook-tiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sheet.png");
        RgbaImage::from_fn(40, 20, |x, y| Rgba([x as u8 * 4, y as u8 * 8, 0, 255]))
            .save(&path)
            .unwrap();
        let options = Options {
            raw: true,
            scale: 0.5,
            max_side: 16,
            tile_side: 16,
            scales: vec![("sheet.png".into(), 1.0)],
            tile: vec![("*.png".into(), None)],
            ..Options::default()
        };
        assert_eq!(
            cook(&dir, &path, &options),
            Ok(Some((40 * 20 * 4, 3 * 2 * 16 * 16 * 2)))
        );
        let bytes = std::fs::read(&path).unwrap();
        let header = Header::parse(&bytes).unwrap();
        assert_eq!(
            (
                header.image_width,
                header.image_height,
                header.texture_width,
                header.texture_height,
                header.tiles()
            ),
            (40, 20, 16, 16, (3, 2))
        );
        let texels = std::fs::read(dir.join(header.texels)).unwrap();
        let at = |tile: usize, x: u32, y: u32| {
            let i = (tile * 256 + tiled_index(x, y, 16)) * 2;
            u16::from_le_bytes([texels[i], texels[i + 1]])
        };
        let rgb565 = |x: u32, y: u32| {
            let mut out = [0; 2];
            Format::Rgb565.put(&mut out, 0, [x as u8 * 4, y as u8 * 8, 0, 255]);
            u16::from_le_bytes(out)
        };
        assert_eq!(
            at(1, 3, 2),
            rgb565(19, 2),
            "the second tile starts 16 texels in"
        );
        assert_eq!(
            at(5, 7, 3),
            rgb565(39, 19),
            "the corner tile repeats the last column and row"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
