"""Generate exact power-of-two DS texture pages requested by static meshes."""
import json
import struct
from array import array
from fnmatch import fnmatchcase


def page_bounds(x, y, w, h):
    """Match the renderer's 16K texel limit and nearest-neighbour sampling."""
    shift = 0
    while True:
        ex = max(0, (w-1).bit_length()-3)
        ey = max(0, (h-1).bit_length()-3)
        if ex+ey <= 8 and ex <= 7 and ey <= 7:
            return x, y, ex, ey, shift
        w, h = (w+1)//2, (h+1)//2
        shift += 1


def shared_page(width, height):
    return (width * height == 32768 and max(width, height) <= 1024 and
            width & (width-1) == 0 and height & (height-1) == 0)


def requested_bounds(source, key, size, rules):
    """Match configured grids, small shared atlases and optional per-mesh bounds."""
    w, h = size
    boxes = []
    for rule in rules:
        if not fnmatchcase(key, rule["match"]):
            continue
        if rule.get("whole") and (page_bounds(0, 0, w, h)[-1] == 0 or shared_page(w, h)):
            boxes.append((0, 0, w, h))
        if "grid" in rule:
            dx, dy = rule["grid"]
            if not all(type(v) is int and v > 0 for v in (dx, dy)):
                raise ValueError(f"invalid geometry grid for {key}")
            boxes.extend((x, y, dx, dy) for y in range(0, h, dy) for x in range(0, w, dx))
        if rule.get("bounds"):
            description = source.with_suffix(source.suffix + ".pages.json")
            boxes.extend(json.loads(description.read_text(encoding="utf-8")))
    return boxes


def geometry_pages(size, boxes, pixels=None):
    width, height = size
    pages = set()
    for x, y, w, h in boxes:
        if (not all(type(v) is int for v in (x, y, w, h)) or
                not (0 <= x < width and 0 <= y < height and w > 0 and h > 0)):
            raise ValueError(f"invalid geometry bounds {(x, y, w, h)} for {size}")
        if (x, y, w, h) == (0, 0, width, height) and shared_page(w, h) and pixels is not None:
            if geometry_data(array("H", pixels.tobytes()))[0]:
                pages.add((0, 0, w.bit_length()-4, h.bit_length()-4, 0))
            continue
        pages.add(page_bounds(x, y, min(w,width-x), min(h,height-y)))
    return sorted(pages, key=lambda p: (p[1], p[0], p[4], p[3], p[2]))


def geometry_data(block):
    """Use lossless DS indexed textures when they save space, including the palette."""
    colors = [v if v & 32768 else 0 for v in block]
    palette = dict.fromkeys(colors)
    transparent = 0 in palette
    if transparent:
        del palette[0]
    table = ([0] if transparent else []) + list(palette)
    count = 16 if len(table) <= 16 else 256
    if len(table) > count or len(block) <= count*2:
        return 0, block.tobytes()
    indices = {v: i for i, v in enumerate(table)}
    data = bytes(map(indices.__getitem__, colors))
    if count == 16:
        data = bytes(a | b << 4 for a, b in zip(data[::2], data[1::2]))
    colors = struct.pack(f"<{len(table)}H", *table).ljust(count*2, b"\0")
    return (1 if count == 16 else 2) | (8 if transparent else 0), data + colors


def write_geometry(out, pixels, pages, directory, tiles=None):
    width, height = pixels.size
    source = array('H', pixels.tobytes())
    records = bytearray(struct.pack('<I', len(pages)))
    seen = {}
    for x, y, ex, ey, shift in pages:
        w, h, step = 8 << ex, 8 << ey, 1 << shift
        block = array('H')
        for s in range(y, y+h*step, step):
            row = min(height-1, s)*width
            sample = source[row+x:row+min(width, x+w*step):step]
            block.extend(sample)
            if len(sample) < w:
                block.extend(source[row+width-1:row+width]*(w-len(sample)))
        kind, data = geometry_data(block)
        if (kind, data) not in seen:
            pos = (out.tell()+511) & ~511
            out.seek(pos)
            seen[kind, data] = pos | kind
            out.write(data)
        address = seen[kind, data]
        records.extend(struct.pack('<HHII', x, y, ex | ey<<3 | shift<<6, address))
        if (tiles is not None and kind == 1 and (w, h, step) == (128, 64, 1)
                and not (x % 16 or y % 16) and x+w <= width and y+h <= height):
            base = (address & ~511) | 0x80000000
            for row in range(4):
                first = (y//16+row)*((width+15)//16) + x//16
                for col in range(8):
                    tiles[first+col] = base | (row*8+col)
    end = out.tell()
    out.seek(directory)
    out.write(records)
    out.seek(end)
