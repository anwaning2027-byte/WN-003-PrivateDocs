"""Read the three K3 fixture outputs independently with Pillow."""
from hashlib import sha256
from pathlib import Path
import struct
import sys
from PIL import Image

root = Path(__file__).resolve().parent.parent
evidence = Path(sys.argv[1])
source = (root / "shared/test-vectors/k2-source.png").read_bytes()
assert sha256(source).hexdigest() == "373b86ee49323686fe6eada2e6fed1c96a350385402ce8db1671dc89a8d978c0"
srgb = (root / "core/assets/sRGB-v2-micro.icc").read_bytes()
for suffix, kind, mode in (("jpg", "JPEG", "RGB"), ("png", "PNG", "RGBA"), ("webp", "WEBP", "RGBA")):
    target = evidence / ("k3-output." + suffix)
    data = target.read_bytes()
    with Image.open(target) as image:
        image.load()
        assert image.format == kind and image.mode == mode and image.size == (192, 256)
        assert not image.getexif()
        assert not ({"Comment", "comment", "XML:com.adobe.xmp", "xmp", "exif", "thumbnail"} & image.info.keys())
        if kind == "PNG":
            assert image.info.get("srgb") == 1
        else:
            assert image.info.get("icc_profile") == srgb
        if kind == "JPEG":
            assert len(data) <= 45_000
            assert all(tag in ("APP0", "APP2") for tag, _ in image.applist)
        else:
            assert all(p[3] or p[:3] == (0, 0, 0) for p in image.get_flattened_data())
        if kind == "WEBP":
            offset = 12
            tags = []
            assert data[:4] == b"RIFF" and data[8:12] == b"WEBP"
            assert struct.unpack_from("<I", data, 4)[0] == len(data) - 8
            while offset < len(data):
                tag, length = struct.unpack_from("<4sI", data, offset)
                tags.append(tag)
                offset += 8 + length + (length % 2)
            assert offset == len(data) and tags == [b"VP8X", b"ICCP", b"VP8L"]
        print(kind, image.size, len(data), "SHA256", sha256(data).hexdigest())
