#!/usr/bin/env python3
"""Generate the WorkLens app icons (an outlined "lens" ring) with the stdlib only.

Usage: python3 tools/icons/make_icons.py
Output is deterministic: running it twice yields byte-identical files.
"""
import struct
import zlib
from pathlib import Path

ACCENT = (0xEB, 0x62, 0x00)
OUT = Path(__file__).resolve().parents[2] / "apps/desktop/src-tauri/icons"
SS = 4  # supersampling factor per axis


def ring_rgba(size: int) -> bytes:
    cx = cy = size / 2
    outer = size * 0.46
    inner = outer - size / 10
    rows = []
    for y in range(size):
        row = bytearray([0])  # PNG filter type 0
        for x in range(size):
            hits = 0
            for sy in range(SS):
                for sx in range(SS):
                    px = x + (sx + 0.5) / SS - cx
                    py = y + (sy + 0.5) / SS - cy
                    d2 = px * px + py * py
                    if inner * inner <= d2 <= outer * outer:
                        hits += 1
            alpha = round(255 * hits / (SS * SS))
            row += bytes((*ACCENT, alpha))
        rows.append(bytes(row))
    return b"".join(rows)


def chunk(tag: bytes, data: bytes) -> bytes:
    body = tag + data
    return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))


def png(size: int) -> bytes:
    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    idat = zlib.compress(ring_rgba(size), 9)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", idat) + chunk(b"IEND", b"")


def ico(png_bytes: bytes, size: int) -> bytes:
    dim = 0 if size >= 256 else size
    header = struct.pack("<HHH", 0, 1, 1)
    entry = struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(png_bytes), 22)
    return header + entry + png_bytes


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    for name, size in [("32x32.png", 32), ("128x128.png", 128), ("128x128@2x.png", 256), ("icon.png", 512)]:
        (OUT / name).write_bytes(png(size))
    (OUT / "icon.ico").write_bytes(ico(png(256), 256))


if __name__ == "__main__":
    main()
