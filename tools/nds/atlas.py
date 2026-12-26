"""Lossless 32px texture pages for the DS geometry engine."""
from array import array
from itertools import groupby
import struct


def page(raw):
    colors = [v if v & 32768 else 0 for v in struct.unpack("<1024H", raw)]
    palette = dict.fromkeys(colors)
    if not any(colors):
        return 0, b""
    transparent = 0 in palette
    if transparent:
        del palette[0]
    table = ([0] if transparent else []) + list(palette)
    if len(table) > 64:
        return 4, raw
    indices = {v: i for i, v in enumerate(table)}
    data = bytes(map(indices.__getitem__, colors))
    count = 16 if len(table) <= 16 else 64
    if count == 16:
        data = bytes(a | b << 4 for a, b in zip(data[::2], data[1::2]))
    return (1 if count == 16 else 2) | (8 if transparent else 0), (
        data + struct.pack(f"<{len(table)}H", *table).ljust(2*count, b"\0"))


def write_pages(out, pixels, label):
    w, h = pixels.size
    pos = (out.tell()+511) & ~511
    out.seek(pos)
    offsets = []
    end = pos + 4*((w+31)//32)*((h+31)//32)
    out.seek((end+511) & ~511)
    seen = {}
    for y in range(0, h, 32):
        for x in range(0, w, 32):
            tile = pixels.crop((x, y, x+32, y+32))
            kind, data = page(tile.tobytes())
            if not kind:
                offsets.append(0)
                continue
            if (kind, data) not in seen:
                seen[kind, data] = out.tell() | kind
                out.write(data)
            offsets.append(seen[kind, data])
    end = out.tell()
    out.seek(pos)
    out.write(struct.pack(f"<{len(offsets)}I", *offsets))
    out.seek(end)
    if not 0 < label < 32 or pos >= 1 << 27:
        raise ValueError("texture directory exceeds the 27-bit offset range")
    out.write(struct.pack("<I", pos | label << 27))


def write_hints(target, config):
    names = config["backgrounds"] + config["textures"]
    if len(names) > 31 or len(config["hints"]) > 32:
        raise ValueError("too many texture sets")
    header = bytearray(16*max(10, len(config["hints"])))
    pages = bytearray()
    for i, hint in enumerate(config["hints"]):
        name, x, y = hint["at"]
        start = len(pages)
        for group in hint["warm"]:
            for path, indices in group.items():
                for index in indices:
                    pages.extend(struct.pack("<HH", names.index(path)+1, index))
        overlay = hint.get("overlay", False)
        once = hint.get("once", False)
        if not isinstance(overlay, bool) or not isinstance(once, bool):
            raise ValueError("expected boolean overlay and once flags")
        flags = int(overlay) | int(once) << 1
        struct.pack_into("<HHHHII", header, i*16, names.index(name)+1, x, y, flags,
                         len(header)+start, len(header)+len(pages))
    (target/"hud.pages").write_bytes(header+pages)


def row_runs(tile):
    """End column and palette index for each run. Index zero is transparent."""
    width, height = tile.size
    colors = array("H", tile.tobytes())
    index = {0: 0}
    offsets = [0]
    runs = []
    for y in range(height):
        x = 0
        for color, pixels in groupby(colors[y*width:(y+1)*width]):
            x += sum(1 for _ in pixels)
            code = index.setdefault(color, len(index)) if color & 0x8000 else 0
            runs.append(x | code << 8)
        offsets.append(len(runs))
    if len(index) > 256 or 1 + len(index) + len(offsets) + len(runs) > 1024:
        return None
    data = array("H", [len(index), *index, *offsets, *runs]).tobytes()
    return data + bytes(-len(data) % 4)


def write_blits(target, source, labels, regions, load):
    """One bounded read per sprite even when several strips use it."""
    table = []
    for name, grids in regions.items():
        if name not in labels:
            raise ValueError(f"unknown blit atlas {name}")
        picture = load(source/name)
        for group in grids:
            if len(group) != 6 or not all(type(v) is int for v in group):
                raise ValueError(f"invalid blit grid for {name}")
            left, top, w, h, nx, ny = group
            if not (0 < w <= 255 and 0 < h <= 255 and nx > 0 and ny > 0 and
                    0 <= left < left+w*nx <= min(picture.width, 65536) and
                    0 <= top < top+h*ny <= min(picture.height, 65536)):
                raise ValueError(f"blit grid outside {name}")
            for y in range(top, top+h*ny, h):
                for x in range(left, left+w*nx, w):
                    data = row_runs(picture.crop((x, y, x+w, y+h)))
                    if data is not None:
                        if len(table) >= 64:
                            raise ValueError("too many touch-screen sprites")
                        table.append(((labels[name], x, y, w, h, len(data)), data))
    if not table and not (target/"hud.runs").exists():
        return
    directory = bytearray(struct.pack("<I", len(table)))
    with (target/"hud.runs").open("wb") as out:
        out.seek(4+len(table)*16)
        for meta, data in table:
            directory.extend(struct.pack("<6HI", *meta, out.tell()))
            out.write(data)
        out.seek(0)
        out.write(directory)


def write_masks(target, source, labels, regions, load):
    """Store white-on-transparent strips as one bit per texel."""
    boxes = []
    for name, rects in regions.items():
        if name not in labels:
            raise ValueError(f"unknown mask atlas {name}")
        picture = load(source/name)
        for rect in rects:
            if len(rect) != 4 or not all(type(v) is int for v in rect):
                raise ValueError(f"invalid mask rectangle for {name}")
            x, y, w, h = rect
            if (w % 8 or not 0 <= x < x+w <= min(picture.width, 65535) or
                    not 0 <= y < y+h <= min(picture.height, 65535)):
                raise ValueError(f"mask outside {name} or width not a multiple of eight")
            if len(boxes) == 8 or w*h > 1536*8:
                raise ValueError("touch-screen masks exceed the cache")
            values = array("H", picture.crop((x, y, x+w, y+h)).tobytes())
            if any(c & 0x8000 and c != 0xffff for c in values):
                raise ValueError(f"expected a white mask in {name}")
            bits = bytes(sum((c >> 15) << i for i, c in enumerate(values[j:j+8]))
                         for j in range(0, len(values), 8))
            boxes.append(((labels[name], x, y, w, h), bits))
    path = target/"hud.mask"
    if not boxes and not path.exists():
        return
    data = bytearray(struct.pack("<I", len(boxes)) + bytes(len(boxes)*12))
    for i, (box, pixels) in enumerate(boxes):
        struct.pack_into("<6H", data, 4+i*12, *box, len(data))
        data.extend(pixels)
    data.extend(bytes(-len(data) % 4))
    if len(data) > 1536:
        raise ValueError("touch-screen masks exceed the cache")
    path.write_bytes(data)
