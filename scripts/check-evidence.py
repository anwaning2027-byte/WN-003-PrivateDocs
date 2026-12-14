"""Read back the K2 output independently from Rust using Pillow and PNG CRCs."""
from hashlib import sha256
import json
from pathlib import Path
import struct
import sys
import zlib

from PIL import Image

root = Path(__file__).resolve().parent.parent
result = Path(sys.argv[1])
source = root / "shared" / "test-vectors" / "k2-source.png"
output = result / "k2-output.png"
original = source.read_bytes()
if len(sys.argv) > 2:
    assert sha256(original).hexdigest().lower() == sys.argv[2].lower()
with Image.open(source) as image:
    image.load()
    exif = image.getexif()
    assert image.size == (320, 240)
    assert exif[274] == 6 and exif[272] == "SYNTHETIC-K2-CAMERA"
    assert exif.get_ifd(34853)
    assert "icc_profile" in image.info and "Comment" in image.info
    assert "XML:com.adobe.xmp" in image.info
    assert image.getchannel("A").getextrema() == (0, 255)

data = output.read_bytes()
assert data[:8] == b"\x89PNG\r\n\x1a\n"
offset = 8
kinds = []
while offset < len(data):
    length, kind = struct.unpack_from(">I4s", data, offset)
    end = offset + 8 + length
    assert zlib.crc32(data[offset+4:end]) == struct.unpack_from(">I", data, end)[0]
    kinds.append(kind)
    offset = end + 4
    if kind == b"IEND":
        assert length == 0 and offset == len(data)
        break
assert kinds[:2] == [b"IHDR",b"sRGB"] and kinds[-1] == b"IEND"
assert kinds[2:-1] and all(k == b"IDAT" for k in kinds[2:-1])
with Image.open(output) as image:
    image.load()
    assert image.mode == "RGBA" and image.size == (192, 256)
    assert not image.getexif() and "icc_profile" not in image.info
    assert image.info.get("srgb") == 1
    assert image.getpixel((90, 100)) == (0, 0, 0, 255)
    assert all(p[3] != 0 or p[:3] == (0, 0, 0) for p in image.get_flattened_data())
info = json.loads((result / "k2-image-info.json").read_text())
assert info == {"size":{"width":192,"height":256},"format":"png","bytes":len(data)}
print("Original SHA256", sha256(original).hexdigest())
print("Output SHA256", sha256(data).hexdigest())
print("PNG chunks", kinds, "dimensions", info["size"], "bytes", len(data))
