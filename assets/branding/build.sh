#!/usr/bin/env bash
#
# Rebuilds the Seal brand PNGs, favicon, and checksum manifest from the SVGs.
# Requires rsvg-convert, python3, and sha256sum.
set -euo pipefail

cd "$(dirname "$0")"

icons=(seal-language seal-file seal-compiler)
sizes=(16 24 32 48 64 128 180 192 256 512 1024)

for icon in "${icons[@]}"; do
    for size in "${sizes[@]}"; do
        rsvg-convert --width "$size" --height "$size" \
            --output "png/${icon}-${size}.png" "svg/${icon}.svg"
    done
done

python3 - <<'PY'
import struct
from pathlib import Path

sizes = (16, 32, 48, 256)
payloads = [
    (size, Path(f"png/seal-language-{size}.png").read_bytes())
    for size in sizes
]
header = struct.pack("<HHH", 0, 1, len(payloads))
directory = bytearray()
offset = 6 + 16 * len(payloads)
for size, data in payloads:
    width = 0 if size == 256 else size
    directory += struct.pack(
        "<BBBBHHII", width, width, 0, 0, 1, 32, len(data), offset
    )
    offset += len(data)
Path("favicon.ico").write_bytes(
    header + directory + b"".join(data for _, data in payloads)
)
PY

sha256sum svg/*.svg png/*.png favicon.ico > SHA256SUMS

python3 - <<'PY'
import struct
from pathlib import Path

expected = (16, 24, 32, 48, 64, 128, 180, 192, 256, 512, 1024)
for icon in ("seal-language", "seal-file", "seal-compiler"):
    for size in expected:
        path = Path(f"png/{icon}-{size}.png")
        data = path.read_bytes()
        assert data[:8] == b"\x89PNG\r\n\x1a\n", path
        width, height = struct.unpack(">II", data[16:24])
        assert (width, height) == (size, size), (path, width, height)
        assert data[24] == 8 and data[25] == 6, path

ico = Path("favicon.ico").read_bytes()
reserved, kind, count = struct.unpack("<HHH", ico[:6])
assert (reserved, kind, count) == (0, 1, 4)
for index in range(count):
    entry = ico[6 + index * 16 : 6 + (index + 1) * 16]
    width, height, _, _, planes, bits, length, offset = struct.unpack(
        "<BBBBHHII", entry
    )
    actual = 256 if width == 0 else width
    assert actual in (16, 32, 48, 256), (index, actual)
    assert (planes, bits) == (1, 32), (index, planes, bits)
    payload = ico[offset : offset + length]
    assert payload[:8] == b"\x89PNG\r\n\x1a\n", index
    png_width, png_height = struct.unpack(">II", payload[16:24])
    assert (png_width, png_height) == (actual, actual), index

print("33 PNGs and favicon.ico verified")
PY

echo "Brand assets rebuilt and verified"
