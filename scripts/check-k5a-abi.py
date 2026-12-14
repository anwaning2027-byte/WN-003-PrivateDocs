"""Use the actual Windows C ABI and synthetic samples. Outputs stay outside Git."""
import ctypes as C
import json
import random
import sys
import time
from pathlib import Path

VECTORS = Path(__file__).resolve().parents[1] / "shared/test-vectors"
U32, U64, PTR, SIZE = C.c_uint32, C.c_uint64, C.c_void_p, C.c_size_t


class Handle(C.Structure):
    _fields_ = [("id", U64), ("code", U32), ("reserved", U32)]


class Caps(C.Structure):
    _fields_ = [
        ("flags", U32), ("max_edge", U32), ("max_pixels", U64), ("max_input_bytes", U64),
        ("max_raw_bytes", U64), ("max_pdf_bytes", U64), ("max_working_bytes", U64),
        ("max_items", U32), ("max_sessions", U32), ("max_jobs", U32),
        ("single_plan_version", U32), ("pdf_plan_version", U32), ("max_icc_bytes", U32),
    ]


class Result(C.Structure):
    _fields_ = [
        ("bytes", U64), ("code", U32), ("format", U32), ("width", U32), ("height", U32),
        ("pages", U32), ("reserved", U32),
    ]


class Limits(C.Structure):
    _fields_ = [("working", U64), ("output", U64), ("items", U32), ("reserved", U32)]


class Copied(C.Structure):
    _fields_ = [("bytes", U64), ("code", U32), ("reserved", U32)]


class Progress(C.Structure):
    _fields_ = [
        ("code", U32), ("state", U32), ("phase", U32), ("completed", U32),
        ("total", U32), ("error", U32), ("batch_state", U32), ("reserved", U32),
        ("published_bytes", U64),
    ]


Load = C.CFUNCTYPE(U32, PTR, U32, PTR, SIZE, C.POINTER(SIZE))


def bind(path):
    dll = C.CDLL(str(path))
    signatures = {
        "abi_version": (U32,), "core_version": (U32,), "capabilities": (Caps,),
        "session_open": (Handle, PTR, SIZE),
        "session_open_rgba": (Handle, PTR, SIZE, U32, U32, SIZE, U32, U32, U32, PTR, SIZE),
        "prepare_image": (Handle, U64, U32, U32, PTR, SIZE),
        "prepare_pdf": (Handle, PTR, SIZE, Limits),
        "job_run": (U32, U64, PTR, PTR, PTR),
        "job_poll": (Progress, U64), "job_result": (Result, U64, U32),
        "job_copy": (Copied, U64, U32, U64, PTR, SIZE), "release": (U32, U64),
    }
    for name, (result, *arguments) in signatures.items():
        fn = getattr(dll, "wnpd_" + name)
        fn.restype = result
        fn.argtypes = arguments
        setattr(dll, name, fn)
    return dll


def copy(dll, job, slot=0):
    result = dll.job_result(job, slot)
    assert result.code == 0, result.code
    data = C.create_string_buffer(result.bytes)
    copied = dll.job_copy(job, slot, 0, data, result.bytes)
    assert copied.code == 0 and copied.bytes == result.bytes
    return result, data.raw


def smoke(dll):
    from PIL import Image

    assert dll.abi_version() == 0x00010000 and dll.core_version() == 0x00000100
    caps = dll.capabilities()
    assert (caps.flags, caps.max_pixels, caps.max_items) == (63, 4194304, 64)
    image = (VECTORS / "k2-source.png").read_bytes()
    plan = (VECTORS / "k3-plan.json").read_bytes()
    session = dll.session_open(image, len(image))
    job = dll.prepare_image(session.id, 3, 128, plan, len(plan))
    assert session.code == job.code == 0
    assert dll.release(session.id) == 0 and dll.job_result(job.id, 0).code == 4
    assert dll.job_run(job.id, None, None, None) == 0
    assert dll.job_poll(job.id).state == 3
    result, data = copy(dll, job.id)
    assert (result.width, result.height, result.format) == (192, 256, 2)
    assert len(data) <= 45_000 and data.startswith(b"\xff\xd8")
    assert copy(dll, job.id, 1)[1] != copy(dll, job.id, 2)[1]
    assert dll.release(job.id) == 0 and dll.release(job.id) == 2
    print(f"ABI 1.0/core 0.1.0, Windows comparison and export: {len(data)} bytes")

    original = (VECTORS / "p3.png").read_bytes()
    profile = (VECTORS / "DisplayP3-v2-micro.icc").read_bytes()
    reference = (VECTORS / "p3-lcms-reference.rgb").read_bytes()
    with Image.open(VECTORS / "p3.png") as image:
        w, h = image.size
        rgba = image.convert("RGBA").tobytes()
    direct = dll.session_open_rgba(rgba, len(rgba), w, h, 4 * w, 1, 0, 1, profile, len(profile))
    encoded = dll.session_open(original, len(original))
    assert direct.code == encoded.code == 0
    previews = []
    plan = b'{"version":2}'
    for session in (direct, encoded):
        job = dll.prepare_image(session.id, 2, max(w, h), plan, len(plan))
        assert job.code == 0 and dll.job_run(job.id, None, None, None) == 0
        previews.append(copy(dll, job.id)[1])
        assert dll.release(job.id) == 0 and dll.release(session.id) == 0
    assert previews[0] == previews[1]
    rgb = bytes(v for i, v in enumerate(previews[0]) if i % 4 != 3)
    drift = max(abs(a - b) for a, b in zip(rgb, reference, strict=True))
    assert drift <= 2, drift
    print(f"RGBA ICC and encoded PNG paths agree; independent P3 reference max delta {drift}")


def generate(directory):
    from PIL import Image, ImageDraw

    directory.mkdir(parents=True, exist_ok=True)
    w, h = 4000, 3000
    gradient = Image.linear_gradient("L").resize((w, h))
    base = Image.merge("RGB", (gradient, gradient.transpose(Image.Transpose.FLIP_TOP_BOTTOM), gradient))
    draw = ImageDraw.Draw(base)
    draw.rectangle((153, 405, 2383, 1275), fill=(230, 217, 194))
    draw.ellipse((2032, 1057, 3296, 2588), fill=(71, 95, 132))
    base.save(directory / "12mp-flat.png")
    noise = Image.frombytes("RGB", (w, h), random.Random(41213).randbytes(w * h * 3))
    scene = Image.blend(base, noise, 0.15)
    scene.save(directory / "12mp-scene.jpg", quality=90)
    scene.save(directory / "12mp-scene.webp", quality=85)
    scene.save(directory / "12mp-scene.png", compress_level=3)
    for index in range(4):
        x, y = (index % 2) * 2000, (index // 2) * 1500
        rect = (x, y, x + 2000, y + 1500)
        scene.crop(rect).save(directory / f"scene-{index}.jpg", quality=90)
        noise.crop(rect).save(directory / f"noise-{index}.png", compress_level=1)
    print(f"Prepared deterministic 4000x3000 and 2000x1500 inputs under {directory}")


def peak_working_set():
    class Memory(C.Structure):
        _fields_ = [
            ("size", U32), ("faults", U32), ("peak_working_set", SIZE), ("working_set", SIZE),
            ("peak_paged", SIZE), ("paged", SIZE), ("peak_nonpaged", SIZE), ("nonpaged", SIZE),
            ("pagefile", SIZE), ("peak_pagefile", SIZE),
        ]
    info = Memory()
    process = C.windll.kernel32.GetCurrentProcess
    process.restype = PTR
    memory_info = C.windll.psapi.GetProcessMemoryInfo
    memory_info.argtypes = [PTR, C.POINTER(Memory), U32]
    assert memory_info(process(), C.byref(info), C.sizeof(info))
    return info.peak_working_set


def probe_input(dll, path):
    sample = path.read_bytes()
    start = time.perf_counter()
    result = dll.session_open(sample, len(sample))
    elapsed = (time.perf_counter() - start) * 1000
    print(json.dumps({"input": path.name, "size": len(sample), "result": result.code,
                      "elapsed_ms": round(elapsed, 2), "peak_working_set": peak_working_set()}))
    assert result.code == 22 and result.id == 0


def probe_pdf(dll, directory, kind, count):
    paths = [directory / (f"scene-{i}.jpg" if kind == "scene" else f"noise-{i}.png") for i in range(count)]
    plan = json.dumps({"version": 1, "pages": [{"input_index": i} for i in range(count)]}).encode()
    job = dll.prepare_pdf(plan, len(plan), Limits())
    assert job.code == 0

    @Load
    def load(_, index, destination, length, used):
        try:
            path = paths[index]
            if not destination:
                used[0] = path.stat().st_size
            else:
                data = path.read_bytes()
                if len(data) != length:
                    return 33
                C.memmove(destination, data, length)
                used[0] = len(data)
            return 0
        except (OSError, IndexError):
            return 33

    start = time.perf_counter()
    code = dll.job_run(job.id, None, C.cast(load, PTR), None)
    elapsed = (time.perf_counter() - start) * 1000
    result = dll.job_result(job.id, 0)
    peak = peak_working_set()
    print(json.dumps({"kind": kind, "pages": count, "input_bytes": sum(p.stat().st_size for p in paths),
                      "result": code, "completed": dll.job_poll(job.id).completed,
                      "output": result.bytes, "elapsed_ms": round(elapsed), "peak_working_set": peak}))
    if kind == "noise" and count == 4:
        assert code == result.code == 36
    else:
        assert code == result.code == 0 and result.pages == count
        _, pdf = copy(dll, job.id)
        (directory / f"{kind}-{count}.pdf").write_bytes(pdf)
    assert dll.release(job.id) == 0


if __name__ == "__main__":
    mode, *args = sys.argv[1:]
    if mode == "generate":
        generate(Path(args[0]))
    else:
        dll = bind(Path(args.pop(0)).resolve())
        if mode == "smoke":
            smoke(dll)
        elif mode == "input":
            probe_input(dll, Path(args[0]))
        elif mode == "pdf":
            probe_pdf(dll, Path(args[0]), args[1], int(args[2]))
        else:
            raise SystemExit(f"Unknown mode {mode}")
