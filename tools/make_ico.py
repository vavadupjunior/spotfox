"""Packs PNG renders of the app icon into a Windows .ico file.

Each size is stored as a PNG entry (supported since Windows Vista), so the
renders are used exactly as drawn, transparency included.

Usage: python make_ico.py <out.ico> <16.png> <24.png> ... (PNG files named by size)
"""
import struct
import sys
from pathlib import Path


def png_size(data: bytes) -> tuple[int, int]:
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("not a PNG file")
    return struct.unpack(">II", data[16:24])


def main() -> None:
    out, *pngs = sys.argv[1:]
    images = []
    for path in pngs:
        data = Path(path).read_bytes()
        w, h = png_size(data)
        if w != h or w > 256:
            raise ValueError(f"{path}: icons are square, 256 px at most ({w}x{h})")
        images.append((w, data))
    images.sort()

    header = struct.pack("<HHH", 0, 1, len(images))
    offset = len(header) + 16 * len(images)
    directory = b""
    for size, data in images:
        # Width and height 0 mean 256.
        dim = 0 if size == 256 else size
        directory += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    Path(out).write_bytes(header + directory + b"".join(data for _, data in images))
    print(f"{out}: {', '.join(str(s) for s, _ in images)} px")


if __name__ == "__main__":
    main()
