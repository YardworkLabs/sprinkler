"""Create the emulator fixture and independently check each palette width."""
from array import array
from io import BytesIO
from pathlib import Path
import struct
import sys
import tempfile

from PIL import Image
from cook import encode, stage, coverage_bytes
from atlas import page, row_runs, write_blits, write_hints, write_masks
from geometry import geometry_data, geometry_pages, write_geometry


def check_geometry():
    for colors in (1, 15, 16, 17, 255, 256, 257, 1024):
        for clear in (False, True):
            pixels = array("H", (32768 + i % colors for i in range(1024)))
            if clear:
                pixels[0] = 0
            kind, data = geometry_data(pixels)
            count = colors+int(clear)
            if count > 256:
                assert not kind and data == pixels.tobytes()
                continue
            assert bool(kind & 8) == clear
            small = count <= 16
            assert kind & 7 == (1 if small else 2)
            offset = 512 if small else 1024
            lut = array("H", data[offset:])
            ix = data[:offset]
            if small:
                ix = [k for b in ix for k in (b&15, b>>4)]
            assert array("H", (lut[k] for k in ix)) == pixels
    size = 512, 64
    for colors in (16, 256, 257):
        pixels = array("H", (32768 + i % colors for i in range(32768)))
        image = Image.frombytes("LA", size, pixels.tobytes())
        pages = geometry_pages(size, [(0, 0, *size)], image)
        assert pages == ([(0, 0, 6, 3, 0)] if colors <= 256 else [])
    size = 17, 9
    pixels = array("H", (0x8000+i for i in range(153)))
    picture = Image.frombytes("LA", size, pixels.tobytes())
    pages = geometry_pages(size, [(3,1,14,8), (0,0,17,9), (3,1,14,8)])
    assert pages == [(0,0,2,1,0), (3,1,1,0,0)]
    stream = BytesIO()
    stream.seek(12 + 4*2 + 4 + 12*len(pages))
    write_geometry(stream, picture, pages, 20)
    output = stream.getvalue()
    assert struct.unpack_from("<I", output, 20) == (2,)
    x, y, shape, where = struct.unpack_from("<HHII", output, 36)
    assert (x, y, shape, where%512) == (3, 1, 1, 0)
    assert array("H", output[where:where+32]) == pixels[20:34] + pixels[33:34]*2
    for box in ((-1,0,1,1), (0,9,1,1), (0,0,0,1), (0,0,1,2.5)):
        try:
            geometry_pages(size, [box])
        except ValueError:
            continue
        raise AssertionError(box)


def check_panels():
    colors = array("H", [0, 0x801f, 0x801f, 0xfc00, 0xfc00, 0xfc00, 0x001f, 0])
    image = Image.frombytes("LA", (4, 2), colors.tobytes())
    with tempfile.TemporaryDirectory() as tmp:
        target = Path(tmp)
        names = {"sheet.png": 1}
        write_blits(target, target, names, {"sheet.png": [[0, 0, 4, 2, 1, 1]]}, lambda _: image)
        data = (target / "hud.runs").read_bytes()
        count, label, x, y, w, h, size, offset = struct.unpack_from("<I6HI", data)
        assert (count, label, x, y, w, h, offset) == (1, 1, 0, 0, 4, 2, 20)
        assert size % 4 == 0 and offset + size == len(data)
        words = array("H", data[offset:])
        assert words[:4].tolist() == [3, 0, 0x801f, 0xfc00]
        for j in range(h):
            pixels = []
            for run in words[7+words[4+j]:7+words[5+j]]:
                pixels.extend([words[1+(run >> 8)]] * ((run & 255) - len(pixels)))
            assert pixels == [c if c & 0x8000 else 0 for c in colors[j*w:(j+1)*w]]

        hint = {"at": ["sheet.png", 0, 0], "warm": [{"sheet.png": [5]}], "overlay": True}
        config = {"backgrounds": [], "textures": ["sheet.png"], "hints": [hint]*32}
        write_hints(target, config)
        hints = (target / "hud.pages").read_bytes()
        assert struct.unpack_from("<4H2I", hints, 31*16) == (1, 0, 0, 1, 636, 640)
        assert struct.unpack_from("<2H", hints, 636) == (1, 5)
        write_hints(target, {**config, "hints": [{**hint, "once": True}]})
        assert struct.unpack_from("<4H2I", (target / "hud.pages").read_bytes()) == (1, 0, 0, 3, 160, 164)
        mask = Image.frombytes("LA", (8, 2), array("H", [
            0xffff, 0, 0, 0, 0, 0, 0xffff, 0, 0, 0xffff, 0, 0, 0, 0, 0, 0xffff]).tobytes())
        rect = {"sheet.png": [[0, 0, 8, 2]]}
        write_masks(target, target, names, rect, lambda _: mask)
        assert (target / "hud.mask").read_bytes() == struct.pack(
            "<I6H2B2x", 1, 1, 0, 0, 8, 2, 16, 0x41, 0x82)
        for invalid in (
            lambda: write_masks(target, target, names, rect, lambda _: image.resize((8, 2))),
            lambda: write_masks(target, target, names, {"sheet.png": [[0, 0, 7, 2]]}, lambda _: mask),
            lambda: write_hints(target, {**config, "hints": [hint]*33}),
            lambda: write_hints(target, {**config, "hints": [{**hint, "once": "yes"}]}),
            lambda: write_blits(target, target, names, {"sheet.png": [[0, 0, 5, 2, 1, 1]]}, lambda _: image),
        ):
            try:
                invalid()
            except ValueError:
                continue
            raise AssertionError("invalid atlas configuration accepted")
    noisy = array("H", range(0x8000, 0x8100))
    assert row_runs(Image.frombytes("LA", (16, 16), noisy.tobytes())) is None


def check_exclusions():
    with tempfile.TemporaryDirectory() as tmp:
        source, target = Path(tmp)/"source", Path(tmp)/"target"
        (source/"audio").mkdir(parents=True)
        (source/"data"/"audio").mkdir(parents=True)
        (source/"audio"/"unused.ogg").write_bytes(b"source")
        (source/"data"/"audio"/"entry.bin").write_bytes(b"entry")
        cfg = {"backgrounds": [], "textures": [], "hints": [], "excludeDirectories": ["audio"]}
        stage(source, target, cfg)
        assert not (target/"audio").exists()
        assert (source/"audio"/"unused.ogg").read_bytes() == b"source"
        assert (target/"data"/"audio"/"entry.bin").read_bytes() == b"entry"
        for changes in ({"excludeDirectories": "audio"}, {"excludeDirectories": ["../audio"]},
                        {"textures": ["audio/sheet.png"]}):
            try:
                stage(source, target, {**cfg, **changes})
            except ValueError:
                continue
            raise AssertionError("invalid exclusion accepted")


def check():
    check_exclusions()
    check_geometry()
    check_panels()
    assert coverage_bytes([0,1,2,1,2]) == struct.pack("<I4sI", 0x264, b"ETC1", 5)
    assert page(bytes(2048)) == (0, b"")
    for n in (1, 15, 16, 17, 63, 64, 65, 256):
        for clear in (False, True):
            values = [0 if clear and not i else 0x8000 | i % n for i in range(1024)]
            raw = struct.pack("<1024H", *values)
            mode, data = page(raw)
            if n+clear > 64:
                assert mode == 4 and data == raw
                continue
            assert bool(mode & 8) == clear
            blocks = mode & 7
            assert blocks == (1 if n+clear <= 16 else 2)
            lut = struct.unpack_from("<16H" if blocks == 1 else "<64H", data, blocks*512)
            ix = data[:1024] if blocks == 2 else [k for b in data[:512] for k in (b&15, b>>4)]
            assert [lut[i] for i in ix] == values
    for n in (1, 2, 16, 17, 127, 128, 256):
        values = [i % n for i in range(256)]
        raw = struct.pack("<256H", *values)
        data = encode(raw)
        size = data[0]
        if n >= 128:
            assert data == b"\0" + raw
            continue
        assert size == n
        lut = struct.unpack_from(f"<{n}H", data, 1)
        indices = data[1+2*n:]
        if n == 1:
            indices = bytes(256)
        elif n <= 16:
            indices = [v for b in indices for v in (b & 15, b >> 4)]
        assert [lut[i] for i in indices] == values


if __name__ == "__main__":
    check()
    target = Path(sys.argv[1])
    with tempfile.TemporaryDirectory() as tmp:
        img = Image.new("RGBA", (49, 16), "red")
        img.paste("lime", (0, 0, 8, 16))
        img.paste((0, 0, 0, 0), (16, 0, 32, 16))
        img.paste(img.crop((0, 0, 16, 16)), (32, 0))
        img.save(Path(tmp) / "test.png")
        Image.new("RGBA", (64,64), "lime").save(Path(tmp) / "opaque.png")
        atlas = Image.new("RGBA", (96,32), "red")
        atlas.paste((0,0,0,0), (32,0,64,32))
        atlas.save(Path(tmp) / "atlas.png")
        mask = Image.new("RGBA", (16, 8))
        mask.paste("white", (1, 0, 3, 8))
        mask.save(Path(tmp) / "mask.png")
        floor = Image.new("RGB", (272,80))
        floor.putdata([(((x + 3*y) % 16) * 8, 0, 0)
                       for y in range(80) for x in range(272)])
        floor.save(Path(tmp) / "floor.png")
        stage(Path(tmp), target, {
            "geometry": [{"match": "floor.png", "grid": [128,64]}],
            "backgrounds": ["atlas.png"], "textures": ["mask.png"],
            "blits": {"atlas.png": [[0, 0, 96, 32, 1, 1]]},
            "masks": {"mask.png": [[0, 0, 16, 8]]},
            "hints": [{"at": ["atlas.png", 0, 0], "warm": [{"atlas.png": [2]}]}],
        })
    data = (target / "floor.png").read_bytes()
    assert data[:4] == b"ETP4"
    tiles = struct.unpack_from("<85I", data, 12)
    start = struct.unpack_from("<I", data, 12+4*85+4+8)[0] & ~511
    assert start == 512
    for i, record in enumerate(tiles):
        y, x = divmod(i, 17)
        if x < 16 and y < 4:
            assert record == 0x80000000 | start | (y*8+x%8)
        else:
            assert 0 < record < 0x80000000
    data = (target / "atlas.png").read_bytes()
    assert data[:4] == b"ETP2"
    footer = struct.unpack_from("<I", data, len(data)-4)[0]
    assert footer >> 27 == 1
    first, blank, same = struct.unpack_from("<3I", data, footer & 0x7ffffff)
    assert first == same and first & 15 == 1 and not blank
    hints = (target / "hud.pages").read_bytes()
    assert struct.unpack_from("<4H2I", hints) == (1,0,0,0,160,164)
    assert struct.unpack_from("<2H", hints, 160) == (1,2)
    assert (target / "opaque.png").read_bytes().endswith(coverage_bytes([2]*16))
    data = (target / "test.png").read_bytes()
    magic, w, h, first, blank, same, edge = struct.unpack_from("<4s6I", data)
    assert (magic, w, h) == (b"ETP1", 49, 16)
    assert first == same == 512 and blank == 0 and edge > first
