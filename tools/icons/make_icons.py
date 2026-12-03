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


# Menu-bar template icons: black with alpha, macOS tints them for the
# light and dark menu bar. Shapes on a 16-unit grid, as the GNOME panel
# icons were: a ring, plus a dot (recording), two bars (paused) or "!"
# (degraded).
MENUBAR_SIZE = 36  # 18 pt at 2x


def _in_rect(x, y, x0, y0, w, h):
    return x0 <= x <= x0 + w and y0 <= y <= y0 + h


def menubar_hit(state: str, x: float, y: float) -> bool:
    d2 = (x - 8) ** 2 + (y - 8) ** 2
    if 25 <= d2 <= 49:
        return True
    if state == "recording":
        return d2 <= 9
    if state == "paused":
        return _in_rect(x, y, 5.5, 5, 2, 6) or _in_rect(x, y, 8.5, 5, 2, 6)
    if state == "degraded":
        return _in_rect(x, y, 7, 4.5, 2, 4.5) or _in_rect(x, y, 7, 10, 2, 2)
    return False


def menubar_rgba(state: str, size: int = MENUBAR_SIZE) -> bytes:
    unit = size / 16
    rows = []
    for y in range(size):
        row = bytearray([0])
        for x in range(size):
            hits = 0
            for sy in range(SS):
                for sx in range(SS):
                    if menubar_hit(state, (x + (sx + 0.5) / SS) / unit, (y + (sy + 0.5) / SS) / unit):
                        hits += 1
            row += bytes((0, 0, 0, round(255 * hits / (SS * SS))))
        rows.append(bytes(row))
    return b"".join(rows)


def chunk(tag: bytes, data: bytes) -> bytes:
    body = tag + data
    return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))


def png(size: int, rgba: bytes | None = None) -> bytes:
    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    idat = zlib.compress(ring_rgba(size) if rgba is None else rgba, 9)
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
    for state in ("idle", "recording", "paused", "degraded"):
        (OUT / f"menubar-{state}.png").write_bytes(png(MENUBAR_SIZE, menubar_rgba(state)))


if __name__ == "__main__":
    main()
