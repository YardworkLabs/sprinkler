"""Cook a NitroFS tree. Each PNG becomes independently readable 16x16 RGB555 tiles."""
from pathlib import Path
import shutil
import struct
import sys
import json
import os
from functools import lru_cache

from PIL import Image, ImageChops


@lru_cache(maxsize=4096)
def encode(tile):
    colors = struct.unpack("<256H", tile)
    palette = dict.fromkeys(colors)
    if len(palette) > 127:
        return b"\0" + tile
    palette = {c: i for i, c in enumerate(palette)}
    data = bytes([len(palette)]) + struct.pack(f"<{len(palette)}H", *palette)
    if len(palette) == 1:
        return data
    indices = bytes(map(palette.__getitem__, colors))
    if len(palette) <= 16:
        indices = bytes(a | b << 4 for a, b in zip(indices[::2], indices[1::2]))
    return data + indices


def coverage_bytes(states):
    """Two bits per tile. The host can skip clear tiles and prove opaque coverage."""
    bits = bytearray((len(states)+15)//16*4)
    for i, state in enumerate(states):
        bits[i//4] |= state << (2*(i%4))
    return bytes(bits) + struct.pack("<4sI", b"ETC1", len(states))


def bitmap(source):
    """Store DS RGB555 and one-bit opacity in two little-endian channels."""
    with Image.open(source) as image:
        rgba = image.convert("RGBA")
    r, g, b, a = rgba.split()
    add = ImageChops.add
    low = add(r.point(lambda v: v >> 3), g.point(lambda v: (v & 56) << 2))
    high = add(add(g.point(lambda v: v >> 6), b.point(lambda v: (v >> 3) << 2)),
               a.point(lambda v: 128 if v >= 128 else 0))
    return Image.merge("LA", (low, high))


def cook(source, target, label=0, backdrop=False, bounds=(), *, key="", rules=()):
    from geometry import geometry_pages, requested_bounds, write_geometry
    pixels = bitmap(source)
    w, h = pixels.size
    count = ((w + 15) // 16) * ((h + 15) // 16)
    boxes = requested_bounds(source, key, (w, h), rules)
    pages = geometry_pages((w, h), [*bounds, *boxes], pixels)
    if pages and (label or backdrop):
        raise ValueError("use geometry pages on non-sprite sheets only")
    with target.open("wb") as out:
        out.write(struct.pack("<4sII", b"ETP2" if backdrop else b"ETP3" if label else b"ETP4" if pages else b"ETP1", w, h))
        directory = 12 + count * 4
        size = 4 + 12 * len(pages) if pages else 0
        out.seek((directory + size + 511) & ~511)
        offsets = [0] * count
        if pages:
            write_geometry(out, pixels, pages, directory, offsets)
        seen = {}
        states = []
        for y in range(0, h, 16):
            for x in range(0, w, 16):
                index = len(states)
                if offsets[index]:
                    states.append(2)
                    continue
                tile = pixels.crop((x, y, x + 16, y + 16))
                lo, hi = tile.getchannel(1).getextrema()
                states.append(0 if hi < 128 else 2 if lo >= 128 else 1)
                if hi >= 128:
                    data = encode(tile.tobytes())
                    if data not in seen:
                        seen[data] = out.tell()
                        out.write(data)
                    offsets[index] = seen[data]
        if label:
            from atlas import write_pages
            write_pages(out, pixels, label)
        if 16 <= count <= 4096:
            out.write(coverage_bytes(states))
        out.seek(12)
        out.write(struct.pack(f"<{count}I", *offsets))


def stage(source, target, config=None):
    if target.resolve().is_relative_to(source.resolve()):
        raise ValueError("use a separate output directory")
    labels = {}
    excluded = set()
    if config is not None:
        roots = config.get("excludeDirectories", [])
        if not isinstance(roots, list) or not all(
            isinstance(path, str) and path not in ("", ".", "..") and "/" not in path
            and "\\" not in path and ":" not in path for path in roots
        ):
            raise ValueError("excludeDirectories must list top-level directory names")
        excluded.update(roots)
        sheets = config["backgrounds"] + config["textures"]
        labels = {path: i+1 for i, path in enumerate(sheets)}
        if len(labels) != len(sheets) or len(labels) > 31:
            raise ValueError("use at most 31 distinct GPU sheets")
        for path in labels:
            if Path(path).parts and Path(path).parts[0] in excluded:
                raise ValueError(f"excluded sprite atlas {path}")
            if Path(path).is_absolute() or ".." in Path(path).parts or not (source/path).is_file():
                raise ValueError(f"unknown sprite atlas {path}")
    for root, dirs, names in os.walk(source, followlinks=True):
        if Path(root) == source:
            dirs[:] = [d for d in dirs if d not in excluded]
        dirs.sort()
        for name in sorted(names):
            path = Path(root) / name
            dest = target / path.relative_to(source)
            dest.parent.mkdir(parents=True, exist_ok=True)
            if path.suffix.lower() == ".png":
                key = path.relative_to(source).as_posix()
                cook(path, dest, labels.get(key, 0), bool(config and key in config["backgrounds"]),
                     key=key, rules=(config or {}).get("geometry", ()))
            elif not name.endswith(".png.pages.json"):
                shutil.copyfile(path, dest)


    if config is not None:
        from atlas import write_hints, write_blits, write_masks
        write_hints(target, config)
        write_blits(target, source, labels, config.get("blits", {}), bitmap)
        write_masks(target, source, labels, config.get("masks", {}), bitmap)


if __name__ == "__main__":
    if len(sys.argv) not in (3, 4):
        raise SystemExit("cook.py SOURCE TARGET [ATLAS_CONFIG]")
    stage(Path(sys.argv[1]), Path(sys.argv[2]),
          json.loads(Path(sys.argv[3]).read_text()) if len(sys.argv) == 4 else None)
