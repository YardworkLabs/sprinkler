#!/usr/bin/env python3
"""Touches Azahar's bottom screen for tools/3ds/run-azahar.sh --taps.

Azahar polls a cemuhook (DSU) UDP server for a controller touchpad and feeds it to the emulated HID touch screen,
so the game reads these taps through hidTouchRead like a finger on the console. Azahar maps the pad's range,
min to max, onto the 320x240 screen and truncates. Sending pixel*10+5 over 0..3200 by 0..2400 lands on the pixel.
"""
import argparse
import os
import re
import socket
import struct
import sys
import time
import zlib

SERVER_MAGIC = 0x53555344
PROTOCOL = 1001
PAD_DATA = 0x00100002
WIDTH, HEIGHT, SCALE = 320, 240, 10


def parse(taps):
    parsed = []
    for tap in taps.split():
        m = re.fullmatch(r"(\d+(?:\.\d+)?):(\d+),(\d+)(?:/(\d+(?:\.\d+)?))?", tap)
        if not m or int(m[2]) >= WIDTH or int(m[3]) >= HEIGHT:
            sys.exit(f"run-azahar.sh: --taps: '{tap}' is not T:X,Y[/HOLD] on the 320x240 bottom screen")
        parsed.append((float(m[1]), int(m[2]), int(m[3]), float(m[4] or 0.15)))
    return sorted(parsed)


def pad_data(counter, touch):
    active, x, y = (1, touch[0] * SCALE + 5, touch[1] * SCALE + 5) if touch else (0, 0, 0)
    port = struct.pack("<BBBB6sBB", 0, 2, 2, 1, b"\x00\x00\x00\x00\x00\x01", 5, 1)
    body = (port + struct.pack("<IHBB", counter, 0, 0, 0) + bytes([128] * 4) + bytes(12)
            + struct.pack("<BBHH", active, counter & 0xFF, x, y) + bytes(6)
            + struct.pack("<Q", int(time.monotonic() * 1e6)) + bytes(24))
    header = struct.pack("<IHHIII", SERVER_MAGIC, PROTOCOL, len(body) + 4, 0, 0, PAD_DATA)
    crc = zlib.crc32(header + body)
    return struct.pack("<IHHIII", SERVER_MAGIC, PROTOCOL, len(body) + 4, crc, 0, PAD_DATA) + body


def main():
    args = argparse.ArgumentParser()
    args.add_argument("--port-file", required=True)
    args.add_argument("--start-file", required=True, help="appears at the game's first frame; tap times count from it")
    args.add_argument("--log", required=True)
    args.add_argument("taps")
    args = args.parse_args()
    taps = parse(args.taps)

    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("127.0.0.1", 0))
    with open(args.port_file + ".part", "w") as f:
        f.write(str(sock.getsockname()[1]))
    os.replace(args.port_file + ".part", args.port_file)

    # Azahar asks for pad data every 3 s from its own port. The first request says where to send.
    client = None
    counter = 0

    def poll(timeout):
        nonlocal client
        sock.settimeout(timeout)
        try:
            _, client = sock.recvfrom(128)
        except socket.timeout:
            pass

    def send(touch):
        nonlocal counter
        # Loopback does not drop datagrams in practice, but a repeat costs nothing and the counter skips stale ones.
        for _ in range(3):
            counter += 1
            sock.sendto(pad_data(counter, touch), client)
            time.sleep(0.005)

    while not os.path.exists(args.start_file):
        poll(0.05)
    start = time.monotonic()
    with open(args.log, "w") as log:
        for at, x, y, hold in taps:
            while time.monotonic() - start < at or client is None:
                poll(max(0.01, min(0.05, at - (time.monotonic() - start))))
            down = time.monotonic() - start
            send((x, y))
            while time.monotonic() - start < down + hold:
                poll(0.01)
                send((x, y))
            send(None)
            log.write(f"{down:.2f}s: touched {x},{y} for {hold:.2f}s\n")
            log.flush()


if __name__ == "__main__":
    main()
