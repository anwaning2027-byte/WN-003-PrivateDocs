"""Read K4 synthetic outputs independently with pypdf and Pillow."""
import re
import sys
from pathlib import Path

from PIL import Image
from pypdf import PdfReader
from pypdf.generic import ContentStream

evidence = Path(sys.argv[1])
profile_bytes = (Path(__file__).resolve().parents[1] / "core/assets/sRGB-v2-micro.icc").read_bytes()


def near(a, b):
    return abs(float(a) - float(b)) < 0.002


def check(path, page_size, shapes, margin=24):
    reader = PdfReader(path, strict=True)
    assert set(reader.trailer) == {"/Size", "/Root"}
    assert reader.metadata is None and reader.xmp_metadata is None
    assert not reader.attachments
    root = reader.trailer["/Root"]
    assert set(root) == {"/Type", "/Pages"}
    tree = root["/Pages"]
    assert set(tree) == {"/Type", "/Kids", "/Count"}
    assert tree["/Count"] == len(shapes) == len(reader.pages)
    for page, (width, height, expected) in zip(reader.pages, shapes, strict=True):
        assert set(page) == {"/Type", "/Parent", "/MediaBox", "/Contents", "/Resources"}
        assert set(page["/Resources"]) == {"/XObject"}
        resources = page["/Resources"]["/XObject"]
        assert set(resources) == {"/Im0"}
        image = resources["/Im0"]
        assert set(image) == {"/Type", "/Subtype", "/Filter", "/Width", "/Height", "/ColorSpace", "/BitsPerComponent"}
        assert image["/Type"] == "/XObject" and image["/Subtype"] == "/Image"
        assert image["/Filter"] == "/FlateDecode" and image["/BitsPerComponent"] == 8
        assert (image["/Width"], image["/Height"]) == (width, height)
        color = image["/ColorSpace"]
        profile = color[1].get_object()
        assert color[0] == "/ICCBased" and set(profile) == {"/N", "/Alternate"}
        assert profile["/N"] == 3 and profile["/Alternate"] == "/DeviceRGB"
        assert profile.get_data() == profile_bytes
        pixels = image.get_data()
        assert len(pixels) == width * height * 3
        for x, y, rgb in expected:
            start = (y * width + x) * 3
            assert pixels[start : start + 3] == bytes(rgb), (path, x, y, pixels[start : start + 3])
        assert set(page["/Contents"]) == set()
        assert all(near(a, b) for a, b in zip(page.mediabox, (0, 0, *page_size), strict=True))
        operations = ContentStream(page["/Contents"], reader).operations
        assert [op for _, op in operations] == [b"q", b"cm", b"Do", b"Q"]
        assert operations[2][0] == ["/Im0"]
        dw, skew1, skew2, dh, left, bottom = map(float, operations[1][0])
        w, h = page_size
        scale = min((w - 2 * margin) / width, (h - 2 * margin) / height)
        assert skew1 == skew2 == 0
        assert near(dw, width * scale) and near(dh, height * scale)
        assert near(left, (w - dw) / 2) and near(bottom, (h - dh) / 2)
    print(f"{path.name}: {len(shapes)} pages, {path.stat().st_size} bytes, ICC/image-only/placement verified")


ordered = [
    (64, 64, [(32, 32, (20, 50, 240))]),
    (120, 60, [(60, 30, (236, 18, 28))]),
    (50, 100, [(25, 50, (10, 230, 30))]),
]
check(evidence / "k4-a4.pdf", (595.2756, 841.8898), ordered)
check(evidence / "k4-letter.pdf", (792, 612), ordered)
check(evidence / "k4-privacy.pdf", (595.2756, 841.8898), [
    (160, 130, [(0, 0, (255, 255, 255)), (7, 0, (187, 187, 187)), (40, 40, (17, 19, 23))]),
])

for margin in (0, 297):
    check(evidence / f"k4-edge-{margin}.pdf", (595.2756, 841.8898), [
        (4096, 1, [(4095, 0, (2, 4, 8))]),
        (1, 4096, [(0, 4095, (8, 4, 2))]),
    ], margin)

for path in (evidence / f"k4-batch-{i}.jpg" for i in (0, 2, 3)):
    with Image.open(path) as image:
        image.load()
        assert image.format == "JPEG" and image.size == (192, 256)
        assert image.info.get("icc_profile") == profile_bytes
        assert not image.getexif()
        assert not any(re.search("exif|xmp|comment", key, re.I) for key in image.info)
        assert path.stat().st_size <= 45_000
    print(f"{path.name}: 192x256, {path.stat().st_size} bytes, JPEG and metadata policy verified")
